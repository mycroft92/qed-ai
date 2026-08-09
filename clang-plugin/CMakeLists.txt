cmake_minimum_required(VERSION 3.20)

# C is enabled even though every source here is C++. LLVMConfig.cmake pulls in
# FindLibEdit, which calls check_include_file() — and that compiles a `.c`
# probe. With only CXX enabled a *clean* configure dies with "try_compile()
# works only for enabled languages", while a re-configure over an existing
# cache succeeds, so the breakage only ever appears to someone cloning fresh.
project(qed-clang-plugin CXX C)

# Point CMake at a Clang installation with development headers, e.g.
#   cmake -B build -DCMAKE_PREFIX_PATH=$(brew --prefix llvm)
find_package(LLVM REQUIRED CONFIG)
find_package(Clang REQUIRED CONFIG)

message(STATUS "Using LLVM ${LLVM_PACKAGE_VERSION} from ${LLVM_DIR}")

add_library(qed-emit-ir MODULE
  src/QedPlugin.cpp
  src/TypeLowering.cpp
  src/FunctionLowering.cpp
)

target_include_directories(qed-emit-ir SYSTEM PRIVATE
  ${LLVM_INCLUDE_DIRS}
  ${CLANG_INCLUDE_DIRS}
)
target_include_directories(qed-emit-ir PRIVATE src)
target_compile_definitions(qed-emit-ir PRIVATE ${LLVM_DEFINITIONS})

set_target_properties(qed-emit-ir PROPERTIES
  CXX_STANDARD 17
  CXX_STANDARD_REQUIRED ON
  CXX_EXTENSIONS OFF
  PREFIX ""
)

if(NOT LLVM_ENABLE_RTTI)
  target_compile_options(qed-emit-ir PRIVATE -fno-rtti)
endif()

# The plugin resolves Clang's symbols from the compiler process that loads it,
# so leave them undefined at link time.
if(APPLE)
  target_link_options(qed-emit-ir PRIVATE -Wl,-undefined,dynamic_lookup -Wl,-flat_namespace)
else()
  target_link_options(qed-emit-ir PRIVATE -Wl,--allow-shlib-undefined)
endif()
