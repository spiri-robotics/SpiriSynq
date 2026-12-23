import { synq, t } from "spirisynq";

await synq.open({ connect: "ws/robot1.local:10000", baseTopic: "dashboard" });

const Counter = synq
  .type("Counter", { id: "0b7e3c52-9a41-4f6d-8e2b-5c19d7a4f803:1" })
  .fields({ value: t.int() })
  .remote("reset", {
    params: { to: t.int().default(0) },
    returns: t.int(),
    run(self, { to }) {
      self.value = to;
      return self.value;
    },
  });

const counter = await Counter.own("./counter");   // this page owns it
counter.value += 1;                               // published as it changes

// Another page would write `Counter.mirror("myhost/counter")`.
const mirror = await Counter.mirror(counter.synq.topic);
console.log(mirror.value);              // 1: the mirror fetched the owner's state
console.log(await mirror.reset({ to: 0 }));   // 0: the call runs on the owner

mirror.synq.on("value", (value) => console.log(`value is now ${value}`));
