// Crashes when it has called itself so often that its stack has far more functions than fit in one answer.
static int deeper(int depth) {
  if (depth == 5000) {
    *(volatile int *)0 = 1;
  }
  return deeper(depth + 1) + 1;
}

int main(void) { return deeper(0); }
