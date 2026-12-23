// Modules `schema generate` writes, from the schemas of the types in fleet.py, against the
// prototype's types: links are typed by the generated type linked to.
import { Link, ObjectNotFound } from "spirisynq";
import { Camera } from "./generated/Camera";
import { Dock } from "./generated/Dock";
import { Rover } from "./generated/Rover";
import { Truck } from "./generated/Truck";

async function generated() {
  const rover = await Rover.mirror("robot1/rover");
  const speed: number = rover.speed;
  const mode: "drive" | "park" = rover.mode;
  const tags: string[] = rover.tags;
  const limit: number = await rover.set_limit({ percent: 80 });
  const camera = rover.camera;
  if (camera !== null && !(camera instanceof Link)) {
    const exposure: number = camera.exposure; // the generated Camera's field
  }
  // @ts-expect-error: the schema says speed is a number
  rover.speed = "fast";
  // @ts-expect-error: `percent` is required
  await rover.set_limit({});

  // Dock and Truck link to each other, and their modules import each other: still typed.
  const truck = await Truck.mirror("robot1/truck");
  const home = truck.home;
  if (home !== null && !(home instanceof Link)) {
    const docked = home.docked;
    if (docked !== null && !(docked instanceof Link)) {
      const back: number | undefined = docked.camera === null ? undefined : 1;
      // @ts-expect-error: a Truck has no such field
      docked.nothing;
    }
  }
  const dock = await Dock.mirror("robot1/dock");
  const missing = rover.camera instanceof ObjectNotFound;
  return [speed, mode, tags, limit, dock, missing, Camera];
}

export const used = [generated];
