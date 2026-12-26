// Starts a child, and runs until the debugger ends both. Their connections to the test show when that happens.
const { spawn } = require("node:child_process");
const net = require("node:net");

// The program must end even though it ignores polite requests to.
process.on("SIGTERM", () => {});
const connection = net.connect(Number(process.argv[2]), "127.0.0.1");
if (process.argv.length === 3) {
  connection.write(process.cwd() + "\n");
  // On Windows, Node would end its child together with itself. On other systems, the child would leave the process group.
  const detached = process.platform === "win32";
  spawn(process.execPath, [...process.argv.slice(1), "child"], { stdio: "inherit", detached });
} else {
  connection.write("child-of-debugged-program\n");
  connection.pipe(connection);
}
// If the test fails to end the program, it ends with the test. An error that nobody handles would pause it instead.
connection.on("error", () => {});
connection.on("close", () => process.exit());
let turn = 0;
setInterval(() => {
  turn += 1;
}, 10);
