// The program of `story` in real.rs, which stops at the call, steps through `add` and reads its variables.
#include <iostream>

namespace {
template <typename Number> Number add(Number a, Number b) {
  Number first = a + b;
  // A comment cannot hold a breakpoint.
  Number second = first + 1;
  return second;
}
} // namespace

int main(int count, char **words) {
  int total = add(40, 2);
  std::cout << words[count - 1] << " " << total << std::endl;
  return 3;
}
