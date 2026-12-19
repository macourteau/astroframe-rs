# The tests, against each library. Part of the source build, and on its own the test of
# a prebuilt package: `cmake -S tests -B build -DCMAKE_PREFIX_PATH=<unpacked package>`.
cmake_minimum_required(VERSION 3.20)

if(NOT TARGET astroframe::astroframe)
  project(astroframe_package_test LANGUAGES C CXX)
  find_package(astroframe ${ASTROFRAME_VERSION} REQUIRED)
  enable_testing()
endif()

foreach(source boundary.cpp mapping.cpp abi_mismatch.cpp c_caller.c)
  get_filename_component(test ${source} NAME_WE)
  foreach(library astroframe shared)
    set(name ${test}_${library})
    add_executable(${name} ${source})
    target_link_libraries(${name} PRIVATE astroframe::${library})
    if(WIN32 AND library STREQUAL shared)
      # Windows has no rpath: the DLL is looked for beside the program.
      add_custom_command(TARGET ${name} POST_BUILD
        COMMAND ${CMAKE_COMMAND} -E copy_if_different
          $<TARGET_FILE:astroframe::shared> $<TARGET_FILE_DIR:${name}>)
    endif()
    add_test(NAME ${name} COMMAND ${name})
  endforeach()
endforeach()
