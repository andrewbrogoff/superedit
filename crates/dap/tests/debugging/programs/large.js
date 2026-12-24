// Has an array that is too large to show, one that is just small enough, and a small value to look at afterwards.
function add(small) {
  return small.first + small.second;
}

const large = Array.from({ length: 100000 }, (_, index) => index);
const hundred = large.slice(0, 100);
console.log(add({ first: 1, second: 2 }));
