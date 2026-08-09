// Where the bug surfaces. This file is byte-identical between the two runs;
// only its callee changes.
int *get_config(void);

int read_setting(void) {
  int *p = get_config();
  return *p;
}
