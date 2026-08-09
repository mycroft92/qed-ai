// The fixed version. Nothing else in the three-file program changes, yet the
// finding in reader.c disappears — because this procedure's summary changed
// and propagated to its caller.
static int fallback = 0;

int *get_config(void) {
  return &fallback;
}
