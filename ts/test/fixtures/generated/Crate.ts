// Crate, built from Crate.schema.json by `schema generate`: regenerate it, don't edit it.
import { synq } from "spirisynq";

export const schema = {
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "x-spirisynq-schema": 3,
  "$id": "urn:uuid:5b7d3f60-8c1a-4e92-b6d4-2f0a7c5e91b3:1",
  "title": "Crate",
  "type": "object",
  "description": "What a depot keeps on a shelf.",
  "properties": {
    "label": {
      "type": "string",
      "default": ""
    },
    "weight": {
      "type": "number",
      "default": 0.0
    }
  }
} as const;

export const Crate = synq.fromSchema(schema);
