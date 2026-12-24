static int endless(int depth) { return endless(depth + 1) + 1; }

int main(void) {
  int large[20000] = {5};
  int hundred[100] = {5};
  return endless(large[0]);
}
