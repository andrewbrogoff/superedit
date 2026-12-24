// Runs until the debugger ends it. The connection to the test shows when that happens.
const net = require("node:net");

// The program must end even though it ignores polite requests to.
process.on("SIGTERM", () => {});
const connection = net.connect(Number(process.argv[2]), "127.0.0.1");
connection.write(process.cwd() + "\n");
// If the test fails to end the program, it ends with the test.
connection.on("close", () => process.exit());
let turn = 0;
setInterval(() => {
  turn += 1;
}, 10);
