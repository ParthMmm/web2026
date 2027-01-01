// Copies one stack's stage between the local `.alchemy/` state and the remote state store.
// Alchemy's own `syncState` mirrors a whole store, so it would delete every other project's
// state from a shared one. This deletes no record, and refuses a destination whose records differ.
// After a failure, run it again: it goes on where it stopped.
//
// Run it in the folder that holds the stack's `.alchemy/`. Without --write it only lists.
//
//   bun tools/copy-state.ts web2026-site prod [--back] [--write]
import { isDeepStrictEqual, parseArgs } from "node:util";

import * as Alchemist from "alchemy/Alchemist";
import { AuthProvidersLive } from "alchemy/Auth/Registry";
import { encodeState, State, StateStoreError } from "alchemy/State";
import type { PersistedState, StateService } from "alchemy/State";
import { Console, Effect, Layer } from "effect";

import { PARTIAL_COPY, remoteState } from "../alchemy.state.ts";

interface CopyRequest {
  readonly stack: string;
  readonly stage: string;
  readonly write: boolean;
}

const fail = (message: string) => Effect.fail(new StateStoreError({ message }));

const partialCopy: PersistedState = {
  actionType: "copy-state",
  downstream: [],
  fqn: PARTIAL_COPY,
  input: undefined,
  inputHash: "",
  kind: "action",
  logicalId: PARTIAL_COPY,
  namespace: undefined,
  status: "running",
};

/** Every record of a stage, and the stack output. */
const readStage = Effect.fn("readStage")(function* readStage(
  store: StateService,
  scope: { readonly stack: string; readonly stage: string }
) {
  const names = yield* store.list(scope);
  const partial = names.includes(PARTIAL_COPY);

  const records = yield* Effect.forEach(
    names.filter((fqn) => fqn !== PARTIAL_COPY).toSorted(),
    (fqn) =>
      store.get({ ...scope, fqn }).pipe(
        Effect.filterOrFail(
          (value) => value !== undefined,
          () =>
            new StateStoreError({ message: `${store.id} cannot read ${fqn}.` })
        ),
        Effect.map((value) => ({ fqn, value }))
      ),
    { concurrency: 1 }
  );

  return { output: yield* store.getOutput(scope), partial, records };
});

type Stage = Effect.Success<ReturnType<typeof readStage>>;

const same = (left: Partial<Stage>, right: Partial<Stage>) =>
  isDeepStrictEqual(encodeState(left), encodeState(right));

const allStages = Effect.fn("allStages")(function* allStages(
  store: StateService
) {
  const stacks = yield* Effect.forEach(
    yield* store.listStacks(),
    (stack) =>
      store
        .listStages(stack)
        .pipe(
          Effect.map((stages) => stages.map((stage) => `${stack}/${stage}`))
        ),
    { concurrency: 1 }
  );

  return stacks.flat().join(", ") || "nothing";
});

/**
 * Opens the destination only once the source is read and sound. Returns the
 * names of the records. Their values hold secrets, so nothing prints them.
 */
export const copyStage = Effect.fn("copyStage")(function* copyStage(
  openFrom: Effect.Effect<StateService, StateStoreError>,
  openTo: Effect.Effect<StateService, StateStoreError>,
  { write, ...scope }: CopyRequest
) {
  const at = `${scope.stack}/${scope.stage}`;
  const from = yield* openFrom;
  const source = yield* readStage(from, scope);

  if (source.partial) {
    return yield* fail(`${at} in ${from.id} is itself a partial copy.`);
  }

  if (source.records.length === 0) {
    return yield* fail(
      `${from.id} has no records for ${at}. It has: ${yield* allStages(from)}.`
    );
  }

  const to = yield* openTo;
  const existing = yield* readStage(to, scope);
  const there = new Set(existing.records.map(({ fqn }) => fqn));
  const shared = source.records.filter(({ fqn }) => there.has(fqn));

  if (
    !same({ records: existing.records }, { records: shared }) ||
    (existing.output !== undefined &&
      !same({ output: existing.output }, { output: source.output }))
  ) {
    return yield* fail(
      `${to.id} already has records for ${at} that differ from ${from.id}.`
    );
  }

  if (write) {
    yield* Effect.gen(function* copy() {
      yield* to.set({ ...scope, fqn: PARTIAL_COPY, value: partialCopy });
      yield* Effect.forEach(
        source.records.filter(({ fqn }) => !there.has(fqn)),
        (record) => to.set({ ...scope, ...record }),
        { concurrency: 1 }
      );

      if (source.output !== undefined) {
        yield* to.setOutput({ ...scope, value: source.output });
      }

      const copied = yield* readStage(to, scope);

      if (!same(copied, { ...source, partial: true })) {
        return yield* fail("The copy reads back different.");
      }

      return yield* to.delete({ ...scope, fqn: PARTIAL_COPY });
    }).pipe(
      Effect.mapError(
        ({ message }) =>
          new StateStoreError({
            message: `Partial copy of ${at} in ${to.id}: do not deploy, run this again. ${message}`,
          })
      )
    );
  }

  return source.records.map(({ fqn }) => fqn);
});

const main = Effect.gen(function* main() {
  const { positionals, values } = parseArgs({
    allowPositionals: true,
    options: {
      back: { default: false, type: "boolean" },
      write: { default: false, type: "boolean" },
    },
  });

  const [stack, stage] = positionals;

  if (stack === undefined || stage === undefined) {
    return yield* fail(
      "Usage: copy-state.ts <stack> <stage> [--back] [--write]"
    );
  }

  const local = yield* Alchemist.State.store({ type: "local" });
  const remote = yield* State;

  const [from, to] = values.back
    ? [remote, Effect.succeed(local)]
    : [Effect.succeed(local), remote];

  const names = yield* copyStage(from, to, {
    stack,
    stage,
    write: values.write,
  });

  const done = values.write ? "Copied and read back" : "Would copy";

  return yield* Console.log(
    `${done} ${names.length} records of ${stack}/${stage}, ${values.back ? "remote to local" : "local to remote"}:\n${names.join("\n")}`
  );
});

if (import.meta.main) {
  await Effect.runPromise(
    main.pipe(
      Effect.scoped,
      Effect.provide(
        remoteState.pipe(
          Layer.provide(AuthProvidersLive),
          Layer.provideMerge(Alchemist.layer())
        )
      )
    )
  );
}
