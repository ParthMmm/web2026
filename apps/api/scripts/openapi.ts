import SwaggerParser from "@apidevtools/swagger-parser";
import { Schema } from "effect";
import { OpenApi } from "effect/http-api";
import type { OpenAPI } from "openapi-types";

import { Api } from "../src/http/contract.ts";

const isOpenApiDocument = (
  value: Schema.Json | OpenAPI.Document
): value is OpenAPI.Document =>
  typeof value === "object" &&
  value !== null &&
  !Array.isArray(value) &&
  "openapi" in value &&
  typeof value.openapi === "string";

const document = OpenApi.fromApi(Api);
const text = `${JSON.stringify(document, null, 2)}\n`;
const parsed = Schema.decodeSync(Schema.fromJsonString(Schema.Json))(text);

if (!isOpenApiDocument(parsed)) {
  throw new Error("OpenApi.fromApi did not emit an OpenAPI document");
}

await SwaggerParser.validate(parsed);

const path = new URL("../openapi.json", import.meta.url);

if (process.argv.includes("--check")) {
  if ((await Bun.file(path).text()) !== text) {
    throw new Error("OpenAPI drift: run bun run openapi");
  }
} else {
  await Bun.write(path, text);
}

console.log(`Validated OpenAPI ${document.openapi}`);
