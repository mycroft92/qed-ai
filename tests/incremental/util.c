// Unrelated to the change. An incremental run must reuse this from the cache
// rather than analyzing it again — that reuse is the whole feature.
int clamp(int n) {
  int out = n;
  if (out < 0) {
    out = 0;
  }
  return out;
}
