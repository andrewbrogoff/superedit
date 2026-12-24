// Shuts the debugger out, and has more to say after that.
require("node:inspector").close();
setTimeout(() => console.log("still here"), 500);
