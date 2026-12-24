static int endless(int depth) { return endless(depth + 1) + 1; }

int main(void) { return endless(0); }
