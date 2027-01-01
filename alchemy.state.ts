import {
  CloudflareEnvironment,
  state as cloudflareState,
} from "@alchemy.run/cloudflare";
import { CloudflareApiLive } from "@alchemy.run/cloudflare/Providers";
import {
  STATE_STORE_SCRIPT_NAME,
  STATE_STORE_VERSION,
} from "@alchemy.run/cloudflare/StateStore/Api";
import { observeDeployedVersion } from "@alchemy.run/cloudflare/StateStore/Deploy";
import { ALCHEMY_DEV, localState } from "alchemy";
import { Stage } from "alchemy/Stage";
import { State, StateStoreError } from "alchemy/State";
import type { StateService } from "alchemy/State";
import { Config, Effect, Layer } from "effect";

const PRODUCTION = "prod";

export const isProduction = Stage.pipe(
  Effect.map((stage) => stage === PRODUCTION)
);

/** Names the one stack whose first production deploy is intended, such as `web2026-photos`. */
const newProductionStack = Config.String("NEW_PRODUCTION_STACK").pipe(
  Config.withDefault("")
);

/** tools/copy-state.ts holds this record in a stage until its copy is whole. */
export const PARTIAL_COPY = "copy-state.partial";

const refusal = (stack: string, stage: string, names: readonly string[]) =>
  names.includes(PARTIAL_COPY)
    ? `The state of ${stack}/${stage} is a partial copy. Do not deploy; run tools/copy-state.ts again.`
    : `The state store has no records for ${stack}/${stage}, so this would create production again. ` +
      `Look for its old state first: .alchemy/state/${stack}/ where it was last deployed. Copy it in with ` +
      `tools/copy-state.ts. If it is under another stage, such as live_<user>, stop: the tool keeps the stage's ` +
      `name. Only if this stack was never deployed, set NEW_PRODUCTION_STACK=${stack} for this one command.`;

/**
 * Resource names carry a random suffix that only the state knows. Without its
 * record Alchemy finds nothing to adopt and plans a resource as new, so an
 * empty production stage and a partial copy are refused.
 */
const refuseEmpty = (store: StateService, newStack: string): StateService => {
  const mayBeEmpty = new Set([newStack]);

  return {
    ...store,
    // A destroy lists the stage once more after this, and expects it empty.
    deleteStack: (request) =>
      store
        .deleteStack(request)
        .pipe(Effect.tap(Effect.sync(() => mayBeEmpty.add(request.stack)))),
    list: ({ stack, stage }) =>
      store.list({ stack, stage }).pipe(
        Effect.filterOrFail(
          (names) =>
            names.length > 0
              ? !names.includes(PARTIAL_COPY)
              : stage !== PRODUCTION || mayBeEmpty.has(stack),
          (names) =>
            new StateStoreError({ message: refusal(stack, stage, names) })
        )
      ),
  };
};

export const refuseEmptyProduction = <E, R>(store: Layer.Layer<State, E, R>) =>
  Layer.effect(
    State,
    Effect.all([State, newProductionStack.pipe(Effect.orDie)], {
      concurrency: 1,
    }).pipe(
      Effect.map(([open, newStack]) =>
        open.pipe(Effect.map((opened) => refuseEmpty(opened, newStack)))
      )
    )
  ).pipe(Layer.provide(store));

const requireCurrentStore = Effect.gen(function* requireCurrentStore() {
  const { accountId } = yield* yield* CloudflareEnvironment;

  const version = yield* observeDeployedVersion({
    accountId,
    scriptName: STATE_STORE_SCRIPT_NAME,
  });

  if (version !== STATE_STORE_VERSION) {
    return yield* new StateStoreError({
      message:
        `This Cloudflare account has ${version === undefined ? "no state store" : `a state store at version ${version}`}, ` +
        `and this Alchemy needs version ${STATE_STORE_VERSION}. Nothing was changed. Check the profile.`,
    });
  }

  return version;
});

/**
 * The remote store, if it is there. Opened directly, Alchemy creates a missing
 * store without a question, even for a plan, and offers to upgrade an old one.
 */
export const remoteState = Layer.effect(
  State,
  Effect.all(
    [State, Effect.context<Effect.Services<typeof requireCurrentStore>>()],
    {
      concurrency: 1,
    }
  ).pipe(
    Effect.flatMap(([open, context]) =>
      Effect.cached(
        requireCurrentStore.pipe(
          Effect.orDie,
          Effect.provide(context),
          Effect.andThen(open)
        )
      )
    )
  )
).pipe(Layer.provide([cloudflareState(), CloudflareApiLive()]), Layer.orDie);

/** `alchemy dev` keeps its state in `.alchemy/` and needs no login. */
export const stackState = Layer.unwrap(
  ALCHEMY_DEV.pipe(
    Effect.orDie,
    Effect.map((dev) =>
      dev ? localState() : refuseEmptyProduction(remoteState)
    )
  )
);
