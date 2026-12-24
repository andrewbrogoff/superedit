// Has an array that is too large to show, one that is just small enough, and a small value to look at afterwards.
struct pair {
  int first, second;
};

static int add(struct pair small) {
  return small.first + small.second;
}

int main(void) {
  int large[20000] = {5};
  int hundred[100] = {5};
  struct pair pair = {1, 2};
  return add(pair) + large[0] + hundred[0];
}
