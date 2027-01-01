import { expect, mock, spyOn, test } from "bun:test";

import * as Alchemist from "alchemy/Alchemist";
import { AlchemyContext } from "alchemy/AlchemyContext";
import { AuthProvidersLive } from "alchemy/Auth/Registry";
import { Stage } from "alchemy/Stage";
import {
  InMemoryService,
  inMemoryState,
  State,
  StateStoreError,
} from "alchemy/State";
import type { ResourceState, StateService } from "alchemy/State";
import { ConfigProvider, Effect, Layer, Redacted } from "effect";

import site from "../../alchemy.run";
import { refuseEmptyProduction, stackState } from "../../alchemy.state";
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

const copy = async (from: StateService, to: StateService, write = true) =>
  await Effect.runPromise(
    copyStage(Effect.succeed(from), Effect.succeed(to), { ...scope, write })
  );

const names = async (from: StateService, stack = scope.stack) =>
  await Effect.runPromise(from.list({ ...scope, stack }));

test("a copied stage reads back the same, and other stacks stay", async () => {
  const from = store(
    { "web2026-site": { prod: { Api: record("secret") } } },
    { "web2026-site": { prod: { url: "https://example.com" } } }
  );

  const to = store({ "another-project": { prod: { Db: record("other") } } });

  await copy(from, to, false);
  expect(await names(to)).toEqual([]);

  await copy(from, to);
  expect(await names(to)).toEqual(["Api"]);
  expect(await Effect.runPromise(to.get({ ...scope, fqn: "Api" }))).toEqual(
    record("secret")
  );
  expect(await Effect.runPromise(to.getOutput(scope))).toEqual({
    url: "https://example.com",
  });
  expect(await names(to, "another-project")).toEqual(["Db"]);
});

test("a copy refuses a destination that differs", async () => {
  const from = store({ "web2026-site": { prod: { Api: record("a") } } });

  for (const prod of [{ Api: record("b") }, { Other: record("a") }]) {
    // oxlint-disable-next-line no-await-in-loop -- each case is its own store
    await expect(
      copy(from, store({ "web2026-site": { prod } }))
    ).rejects.toThrow("differ");
  }
});

test("a copy that stops halfway blocks plans, and a rerun finishes it", async () => {
  const records = { A: record("a"), B: record("b"), C: record("c") };
  const from = store({ "web2026-site": { prod: records } });
  const held: Record<string, ResourceState> = {};
  const to = store({ "web2026-site": { prod: held } });

  const failing: StateService = {
    ...to,
    set: (request) =>
      request.fqn === "B"
        ? Effect.fail(new StateStoreError({ message: "offline" }))
        : to.set(request),
  };

  await expect(copy(from, failing)).rejects.toThrow("do not deploy, run this");
  await expect(listed("prod", { records: held })).rejects.toThrow(
    "partial copy"
  );

  await copy(from, to);
  expect(await listed("prod", { records: held })).toEqual(["A", "B", "C"]);
});

test("an empty source names the stages it has, and the remote stays closed", async () => {
  const from = store({
    "web2026-photos": { live_someone: { Db: record("a") } },
  });

  const closed = Effect.die("The remote store was opened.");

  await expect(
    Effect.runPromise(
      copyStage(Effect.succeed(from), closed, { ...scope, write: false })
    )
  ).rejects.toThrow("It has: web2026-photos/live_someone");
});

test("production without state says to look for the old state first", async () => {
  await expect(listed("prod")).rejects.toThrow(
    /old state first.*live_<user>.*NEW_PRODUCTION_STACK/u
  );
});

test("a destroyed production stage may be empty", async () => {
  const left = await Effect.gen(function* destroy() {
    const service = yield* yield* State;

    yield* service.deleteStack(scope);

    return yield* service.list(scope);
  }).pipe(
    Effect.provide(
      refuseEmptyProduction(
        inMemoryState({ "web2026-site": { prod: { Api: record("a") } } })
      )
    ),
    Effect.runPromise
  );

  expect(left).toEqual([]);
});

/** Opens the production store against a fake Cloudflare API, and returns what it asked for. */
const openProduction = async (settings: () => Response) => {
  const writes: string[] = [];

  const respond = mock(
    async (input: Request | string | URL, init?: RequestInit) => {
      const url = input instanceof Request ? input.url : String(input);
      const method = init?.method ?? "GET";

      if (method !== "GET") {
        writes.push(`${method} ${new URL(url).pathname}`);
      }

      return await Promise.resolve(settings());
    }
  );

  const api = spyOn(globalThis, "fetch").mockImplementation(
    Object.assign(respond, { preconnect: fetch.preconnect })
  );

  const result = await Effect.gen(function* open() {
    yield* yield* State;
  }).pipe(
    Effect.provide(
      stackState.pipe(
        Layer.provide(AuthProvidersLive),
        Layer.provide(Layer.succeed(Stage, "prod")),
        Layer.provide(
          ConfigProvider.layer(
            ConfigProvider.fromUnknown({
              CLOUDFLARE_ACCOUNT_ID: "0".repeat(32),
              CLOUDFLARE_API_TOKEN: "fake",
            })
          )
        ),
        Layer.provide(Alchemist.layer())
      )
    ),
    Effect.timeout("4 seconds"),
    Effect.runPromiseExit
  );

  api.mockRestore();

  return { message: String(result), writes };
};

test("a missing or older remote store is refused, not created or upgraded", async () => {
  const missing = await openProduction(() =>
    Response.json(
      {
        errors: [{ code: 10_007, message: "This Worker does not exist." }],
        messages: [],
        result: null,
        success: false,
      },
      { status: 404 }
    )
  );

  expect(missing.writes).toEqual([]);
  expect(missing.message).toContain("no state store");

  const older = await openProduction(() =>
    Response.json({
      errors: [],
      messages: [],
      result: {
        bindings: [
          {
            name: "ALCHEMY_STATE_STORE_VERSION",
            text: "1",
            type: "plain_text",
          },
        ],
      },
      success: true,
    })
  );

  expect(older.writes).toEqual([]);
  expect(older.message).toContain("a state store at version 1");
});
