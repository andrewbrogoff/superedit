function add(small) {
  return small.first + small.second;
}

const large = Array.from({ length: 100000 }, (_, index) => index);
const hundred = large.slice(0, 100);
console.log(add({ first: 1, second: 2 }));
