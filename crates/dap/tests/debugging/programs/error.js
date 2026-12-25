const fail = (text) => JSON.parse(text).missing.name;

try {
  fail("caught");
} catch {
  console.log("went on");
}
fail("{}");
