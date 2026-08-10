// What the C++ standard library looks like on the way in.
//
// The interesting result is the split. Calling a method on an existing object
// lowers cleanly: `std::string` becomes an opaque record and `size()` becomes
// an ordinary call, which is exactly the shape a summary-based analysis wants
// — the method is a procedure with a name, and a model can describe it.
//
// Constructing one does not, and the reason is the same for every case:
// `CXXConstructExpr` and `CXXBindTemporaryExpr` are object *lifetime*, which
// build-order step 7 parks behind the heap domain. Until abstract addresses
// and per-address attributes exist there is nothing honest to lower them to.
#include <string>
#include <vector>
#include <map>

// -- lowers today: methods on an object that already exists ------------------

size_t length(const std::string &s) { return s.size(); }
bool empty(const std::string &s) { return s.empty(); }
void append(std::string &s) { s.push_back('!'); }
const char *raw(const std::string &s) { return s.c_str(); }
char at(const std::string &s, size_t i) { return s[i]; }
void clear(std::vector<int> &v) { v.clear(); }
int count(const std::vector<int> &v) { return (int)v.size(); }
void push(std::vector<int> &v, int x) { v.push_back(x); }
size_t entries(const std::map<int, int> &m) { return m.size(); }

// -- needs object lifetime: construction, temporaries, destruction -----------

std::string greet(const std::string &who) { return "hello, " + who; }
std::string build() { std::string s; s += "a"; return s; }
std::vector<int> make() { return std::vector<int>(); }
std::string copy_of(const std::string &s) { return s; }
