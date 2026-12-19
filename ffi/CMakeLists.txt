cmake_minimum_required(VERSION 3.20)
project(astroframe_ffi LANGUAGES C CXX)

# Builds the Rust library with cargo. A project that adds this directory links
# `astroframe::astroframe` or `astroframe::shared`; the examples and tests are built only when
# this is the top-level project.
option(ASTROFRAME_LIBZSTD "Write zstd, through libzstd, which compiles C" OFF)
set(ASTROFRAME_TARGET_DIR ${CMAKE_CURRENT_BINARY_DIR}/cargo)
set(ASTROFRAME_LIB_DIR ${ASTROFRAME_TARGET_DIR}/release)
include(cmake/astroframe-targets.cmake)
astroframe_add_targets(${CMAKE_CURRENT_SOURCE_DIR}/include ${ASTROFRAME_LIB_DIR})

set(libraries)
# Ninja asks which command makes each file it links.
foreach(target astroframe::astroframe astroframe::shared)
  foreach(property IMPORTED_LOCATION IMPORTED_IMPLIB)
    get_target_property(file ${target} ${property})
    if(file)
      list(APPEND libraries ${file})
    endif()
  endforeach()
endforeach()
add_custom_target(astroframe_rust
  COMMAND cargo build --release --locked --target-dir ${ASTROFRAME_TARGET_DIR}
    $<$<BOOL:${ASTROFRAME_LIBZSTD}>:--features=libzstd>
  WORKING_DIRECTORY ${CMAKE_CURRENT_SOURCE_DIR}
  BYPRODUCTS ${libraries}
  COMMAND_EXPAND_LISTS
  USES_TERMINAL)
add_dependencies(astroframe::astroframe astroframe_rust)
add_dependencies(astroframe::shared astroframe_rust)

if(CMAKE_SOURCE_DIR STREQUAL CMAKE_CURRENT_SOURCE_DIR)
  if(NOT CMAKE_BUILD_TYPE)
    set(CMAKE_BUILD_TYPE Release)
  endif()
  if(MSVC)
    add_compile_options(/W4 /WX /EHsc /utf-8)
  else()
    add_compile_options(-Wall -Wextra -Wpedantic -Werror)
  endif()
  set(CMAKE_CXX_EXTENSIONS OFF)

  foreach(example
      01_header 02_read_image 03_native_samples 04_metadata 05_streaming 06_untrusted
      07_channels_and_bounds 08_write_image 09_lossless_query 10_streamed_copy 11_converters
      12_multi_image 13_xisf_codecs 14_sample_hooks convert)
    add_executable(${example} examples/cpp/${example}.cpp)
    target_link_libraries(${example} PRIVATE astroframe::astroframe)
  endforeach()

  enable_testing()
  add_subdirectory(tests)
endif()
