// The buggy version: get_config() always returns null.
// Its counterpart is config_v2.c. See scripts/incremental.sh.
int *get_config(void) {
  return 0;
}
