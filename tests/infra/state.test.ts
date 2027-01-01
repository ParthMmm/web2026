import { expect, test } from "bun:test";

import * as Alchemist from "alchemy/Alchemist";
import { AlchemyContext } from "alchemy/AlchemyContext";
import { Stage } from "alchemy/Stage";
import { InMemoryService, inMemoryState, State } from "alchemy/State";
import type { ResourceState } from "alchemy/State";
import { ConfigProvider, Effect, Layer, Redacted } from "effect";

import site from "../../alchemy.run";
import { refuseEmptyProduction } from "../../alchemy.state";
import photos from "../../apps/api/alchemy.run";
import { copyStage } from "../../tools/copy-state";

const record = (token: string): ResourceState => ({
  attr: { name: "web2026-site-api-prod-abc" },
  bindings: [],
  downstream: [],
  fqn: "Api",
  instanceId: "00",
  logicalId: "Api",
  namespace: undefined,
  props: { token: Redacted.make(token) },
  providerVersion: 0,
  resourceType: "Test",
  status: "created",
});

const store = (...[state, outputs]: Parameters<typeof InMemoryService>) =>
  Effect.runSync(InMemoryService(state, outputs));

const listed = async (
  stage: string,
  {
    env = {},
    records = {},
  }: {
    readonly env?: Record<string, string>;
    readonly records?: Record<string, ResourceState>;
  } = {}
) =>
  await Effect.gen(function* list() {
    const service = yield* yield* State;

    return yield* service.list({ stack: "web2026-site", stage });
  }).pipe(
    Effect.provide(
      refuseEmptyProduction(
        inMemoryState({ "web2026-site": { prod: records } })
      ).pipe(
        Layer.provide(ConfigProvider.layer(ConfigProvider.fromUnknown(env)))
      )
    ),
    Effect.runPromise
  );

test("production without state is refused, so nothing is planned as new", async () => {
  await expect(listed("prod")).rejects.toThrow("tools/copy-state.ts");
  await expect(
    listed("prod", { env: { NEW_PRODUCTION_STACK: "web2026-photos" } })
  ).rejects.toThrow("no records for web2026-site/prod");
});

test("production with state, a named new stack and other stages pass", async () => {
  expect(await listed("prod", { records: { Api: record("a") } })).toEqual([
    "Api",
  ]);
  expect(
    await listed("prod", { env: { NEW_PRODUCTION_STACK: "web2026-site" } })
  ).toEqual([]);
  expect(await listed("preview")).toEqual([]);
});

const inDev = Layer.effect(
  AlchemyContext,
  AlchemyContext.pipe(Effect.map((context) => ({ ...context, dev: true })))
);

const services = Layer.mergeAll(
  inDev,
  Layer.succeed(Stage, "prod"),
  ConfigProvider.layer(
    ConfigProvider.fromUnknown({ OWNER_TOKEN: "t".repeat(32) })
  )
).pipe(Layer.provideMerge(Alchemist.layer()));

/** Compiles the stack for prod as `alchemy dev` would, which needs no login. */
const productionPolicies = async (stack: typeof site | typeof photos) => {
  const { name, resources } = await stack.pipe(
    Effect.provide(services),
    Effect.scoped,
    Effect.runPromise
  );

  return {
    name,
    resources: Object.fromEntries(
      Object.entries(resources).map(([id, resource]) => [
        id,
        resource.RemovalPolicy,
      ])
    ),
  };
};

// A changed stack name or id makes Alchemy create the resource again.
test("both stacks keep their names and ids, and protect what holds data", async () => {
  expect(await productionPolicies(site)).toEqual({
    name: "web2026-site",
    resources: {
      NowPlaying: "protect",
      Website: "destroy",
      "Website/Dev": "destroy",
    },
  });
  expect(await productionPolicies(photos)).toEqual({
    name: "web2026-photos",
    resources: {
      Db: "protect",
      PhotosApi: "destroy",
      Private: "protect",
      Public: "protect",
    },
  });
});

const scope = { stack: "web2026-site", stage: "prod" };

test("a copied stage reads back the same, and other stacks stay", async () => {
  const from = store(
    { "web2026-site": { prod: { Api: record("secret") } } },
    { "web2026-site": { prod: { url: "https://example.com" } } }
  );

  const other = { Db: record("other") };
  const to = store({ "another-project": { prod: other } });

  await Effect.runPromise(copyStage(from, to, { ...scope, write: false }));
  expect(await Effect.runPromise(to.list(scope))).toEqual([]);

  await Effect.runPromise(copyStage(from, to, { ...scope, write: true }));

  expect(await Effect.runPromise(to.get({ ...scope, fqn: "Api" }))).toEqual(
    record("secret")
  );
  expect(await Effect.runPromise(to.getOutput(scope))).toEqual({
    url: "https://example.com",
  });
  expect(
    await Effect.runPromise(
      to.list({ stack: "another-project", stage: "prod" })
    )
  ).toEqual(["Db"]);
});

test("a copy refuses an empty source and a destination that has records", async () => {
  const full = store({ "web2026-site": { prod: { Api: record("a") } } });
  const request = { ...scope, write: true };

  await expect(
    Effect.runPromise(copyStage(store(), full, request))
  ).rejects.toThrow("has no records");
  await expect(
    Effect.runPromise(copyStage(full, full, request))
  ).rejects.toThrow("already has records");
});
