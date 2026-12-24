// Calls itself until the stack is full, which stops it in the debugger with far more functions than fit in one answer.
static int endless(int depth) { return endless(depth + 1) + 1; }

int main(void) { return endless(0); }
