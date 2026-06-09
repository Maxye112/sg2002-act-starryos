#include <unistd.h>

static unsigned long len(const char* s) {
  unsigned long n = 0;
  while (s && s[n]) ++n;
  return n;
}

int main(void) {
  const char* msg = "[loader_probe] main_ok\n";
  (void)write(2, msg, len(msg));
  return 0;
}
