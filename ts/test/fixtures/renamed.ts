// A second type named `Crate`, for the command line's check that two types don't write one file.
// It is a different type: its `$id` says so.
import { synq } from "spirisynq";

export const Crate = synq.fromSchema({
  $schema: "https://json-schema.org/draft/2020-12/schema",
  "x-spirisynq-schema": 3,
  $id: "urn:uuid:9a8b7c6d-5e4f-4a01-9b8c-7d6e5f4a3b2c:1",
  title: "Crate",
  type: "object",
  properties: { other: { type: "string", default: "" } },
});
