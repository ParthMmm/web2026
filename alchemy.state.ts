import { state as cloudflareState } from "@alchemy.run/cloudflare";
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

/**
 * Resource names carry a random suffix that only the state knows. Against an
 * empty stage Alchemy finds nothing to adopt and plans every Worker, bucket and
 * database as new, so an empty production stage is refused.
 */
const refuseEmpty = (store: StateService, newStack: string): StateService => ({
  ...store,
  list: (request) =>
    store.list(request).pipe(
      Effect.filterOrFail(
        (records) =>
          records.length > 0 ||
          request.stage !== PRODUCTION ||
          request.stack === newStack,
        () =>
          new StateStoreError({
            message:
              `The state store has no records for ${request.stack}/${PRODUCTION}, so this would create ` +
              `production again. Copy its state in first (tools/copy-state.ts). If this stack was never ` +
              `deployed, set NEW_PRODUCTION_STACK=${request.stack} for this one command.`,
          })
      )
    ),
});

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

/** `alchemy dev` keeps its state in `.alchemy/` and needs no login. */
export const stackState = Layer.unwrap(
  ALCHEMY_DEV.pipe(
    Effect.orDie,
    Effect.map((dev) =>
      dev ? localState() : refuseEmptyProduction(cloudflareState())
    )
  )
);
