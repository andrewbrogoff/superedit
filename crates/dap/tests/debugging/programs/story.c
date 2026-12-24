// The program of `story` in real.rs, which stops at the call, steps through `add` and reads its variables.
#include <stdio.h>

static int add(int a, int b) {
  int first = a + b;
  // A comment cannot hold a breakpoint.
  int second = first + 1;
  return second;
}

int main(int count, char **words) {
  int total = add(40, 2);
  printf("%s %d\n", words[count - 1], total);
  return 3;
}
