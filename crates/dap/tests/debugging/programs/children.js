const { fork } = require("node:child_process");
const { Worker, isMainThread } = require("node:worker_threads");

if (process.argv[2]) {
  console.log("from the child");
} else if (isMainThread) {
  fork(__filename, ["child"]).on("exit", () => {
    new Worker(__filename).on("exit", () => console.log("the child has ended"));
  });
}
