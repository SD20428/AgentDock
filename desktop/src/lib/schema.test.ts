// Validates the shared fixtures against the JSON schema with Ajv, i.e. the same
// contract the Python prototype uses (jsonschema).
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import Ajv2020 from "ajv/dist/2020";
import addFormats from "ajv-formats";
import { describe, expect, it } from "vitest";

const root = join(import.meta.dirname, "..", "..");
const schema = JSON.parse(readFileSync(join(root, "schemas", "agentdock-event-v1.schema.json"), "utf8"));
const ajv = new Ajv2020({ allErrors: true });
addFormats(ajv);
const validate = ajv.compile(schema);

describe("agentdock-event-v1 schema (TypeScript side)", () => {
  const dir = join(root, "src-tauri", "tests", "fixtures", "schema");
  for (const file of readdirSync(dir)) {
    it(file, () => {
      const data = JSON.parse(readFileSync(join(dir, file), "utf8"));
      expect(validate(data)).toBe(file.startsWith("valid-"));
    });
  }
});
