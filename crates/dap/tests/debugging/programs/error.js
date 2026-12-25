// Handles its first error, but not the second one, which comes from the same place.
const fail = (text) => JSON.parse(text).missing.name;

try {
  fail("caught");
} catch {
  console.log("went on");
}
fail("{}");
