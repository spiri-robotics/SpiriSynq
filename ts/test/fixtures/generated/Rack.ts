// Rack, built from Rack.schema.json by `schema generate`: regenerate it, don't edit it.
import { synq } from "spirisynq";
import { Crate } from "./Crate.js";

export const schema = {
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "x-spirisynq-schema": 3,
  "$id": "urn:uuid:5b7d3f60-8c1a-4e92-b6d4-2f0a7c5e91b5:1",
  "x-bases": [
    "urn:uuid:5b7d3f60-8c1a-4e92-b6d4-2f0a7c5e91b4:1"
  ],
  "title": "Rack",
  "type": "object",
  "description": "A Depot that stands in rows: a subclass of the type it extends.",
  "properties": {
    "name": {
      "type": "string",
      "default": ""
    },
    "mode": {
      "type": "string",
      "enum": [
        "drive",
        "park"
      ],
      "default": "park"
    },
    "free": {
      "type": "integer",
      "default": 0
    },
    "shelf": {
      "type": [
        "string",
        "null"
      ],
      "x-yaml-tag": "!Link",
      "x-link": "urn:uuid:5b7d3f60-8c1a-4e92-b6d4-2f0a7c5e91b3:1",
      "default": null
    },
    "rows": {
      "type": "integer",
      "default": 0
    }
  },
  "x-remote-methods": {
    "count_down": {
      "parameters": {
        "type": "object",
        "properties": {
          "start": {
            "type": "integer",
            "default": 3
          }
        },
        "required": [],
        "additionalProperties": false
      },
      "returns": {},
      "x-generator": true
    },
    "reserve": {
      "description": "Give back how many places are left.",
      "parameters": {
        "type": "object",
        "properties": {
          "count": {
            "type": "integer",
            "default": 1
          }
        },
        "required": [],
        "additionalProperties": false
      },
      "returns": {
        "type": "integer"
      }
    },
    "stock_of": {
      "description": "How many of one item are in.",
      "x-key": "stock/{sku}",
      "parameters": {
        "type": "object",
        "properties": {
          "sku": {
            "type": "string"
          }
        },
        "required": [
          "sku"
        ],
        "additionalProperties": false
      },
      "returns": {
        "type": "integer"
      }
    }
  }
} as const;

export const Rack = synq.fromSchema(schema, {
  links: {
    "urn:uuid:5b7d3f60-8c1a-4e92-b6d4-2f0a7c5e91b3:1": () => Crate,
  },
});
