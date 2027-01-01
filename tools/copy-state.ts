// Copies one stack's stage between the local `.alchemy/` state and the remote state store.
// Alchemy's own `syncState` mirrors a whole store, so it would delete every other project's
// state from a shared one. This deletes nothing and refuses a destination that has records.
//
// Run it in the folder that holds the stack's `.alchemy/`. Without --write it only lists.
//
//   bun tools/copy-state.ts web2026-site prod [--back] [--write]
import { isDeepStrictEqual, parseArgs } from "node:util";

import * as Alchemist from "alchemy/Alchemist";
import { encodeState, StateStoreError } from "alchemy/State";
import type { StateService } from "alchemy/State";
import { Console, Effect } from "effect";

interface CopyRequest {
  readonly stack: string;
  readonly stage: string;
  readonly write: boolean;
}

const fail = (message: string) => Effect.fail(new StateStoreError({ message }));

/** Every record of a stage, and the stack output. */
const readStage = Effect.fn("readStage")(function* readStage(
  store: StateService,
  scope: { readonly stack: string; readonly stage: string }
) {
  const names = yield* store.list(scope);

  const records = yield* Effect.forEach(
    names.toSorted(),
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

  return { output: yield* store.getOutput(scope), records };
});

/** Returns the names of the records. Their values hold secrets, so nothing prints them. */
export const copyStage = Effect.fn("copyStage")(function* copyStage(
  from: StateService,
  to: StateService,
  { write, ...scope }: CopyRequest
) {
  const source = yield* readStage(from, scope);
  const existing = yield* to.list(scope);
  const at = `${scope.stack}/${scope.stage}`;

  if (source.records.length === 0) {
    return yield* fail(`${from.id} has no records for ${at}.`);
  }

  if (existing.length > 0) {
    return yield* fail(`${to.id} already has records for ${at}.`);
  }

  if (write) {
    yield* Effect.forEach(
      source.records,
      (record) => to.set({ ...scope, ...record }),
      { concurrency: 1 }
    );

    if (source.output !== undefined) {
      yield* to.setOutput({ ...scope, value: source.output });
    }

    const copied = yield* readStage(to, scope);

    if (!isDeepStrictEqual(encodeState(copied), encodeState(source))) {
      return yield* fail(`${at} reads back different from ${to.id}.`);
    }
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

  const remote = yield* Alchemist.State.store({
    backend: "cloudflare",
    type: "provider",
  });

  const [from, to] = values.back ? [remote, local] : [local, remote];

  const names = yield* copyStage(from, to, {
    stack,
    stage,
    write: values.write,
  });

  const done = values.write ? "Copied and read back" : "Would copy";

  return yield* Console.log(
    `${done} ${names.length} records of ${stack}/${stage}, ${from.id} to ${to.id}:\n${names.join("\n")}`
  );
});

if (import.meta.main) {
  await Effect.runPromise(
    main.pipe(Effect.scoped, Effect.provide(Alchemist.layer()))
  );
}
