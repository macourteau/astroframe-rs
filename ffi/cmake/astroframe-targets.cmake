# Defines `astroframe::astroframe` (static) and `astroframe::shared` over the files cargo builds.
# The source build and the prebuilt package both call this, each with its own directories.

include(CMakeFindDependencyMacro)

function(astroframe_add_targets include_dir lib_dir)
  if(TARGET astroframe::astroframe)
    return()  # Another part of the project found the package first.
  endif()
  set(THREADS_PREFER_PTHREAD_FLAG ON)
  find_dependency(Threads)

  add_library(astroframe::astroframe STATIC IMPORTED GLOBAL)
  set(static "${CMAKE_STATIC_LIBRARY_PREFIX}astroframe_ffi${CMAKE_STATIC_LIBRARY_SUFFIX}")
  set_target_properties(astroframe::astroframe PROPERTIES IMPORTED_LOCATION "${lib_dir}/${static}")
  # What `rustc --print native-static-libs` names beyond the C++ compiler's own defaults.
  if(WIN32)
    set(native kernel32 ntdll userenv ws2_32 dbghelp)
  elseif(APPLE)
    set(native)
  else()
    set(native m ${CMAKE_DL_LIBS})
  endif()
  target_link_libraries(astroframe::astroframe INTERFACE Threads::Threads ${native})

  add_library(astroframe::shared SHARED IMPORTED GLOBAL)
  set(shared "${CMAKE_SHARED_LIBRARY_PREFIX}astroframe_ffi${CMAKE_SHARED_LIBRARY_SUFFIX}")
  set_target_properties(astroframe::shared PROPERTIES IMPORTED_LOCATION "${lib_dir}/${shared}")
  if(WIN32)
    # The name cargo gives an import library.
    set_target_properties(astroframe::shared PROPERTIES
      IMPORTED_IMPLIB "${lib_dir}/astroframe_ffi.dll.lib")
  else()
    # What `build.rs` gives the library. Stated, because CMake otherwise reads it from the file
    # when it configures, and in a source build the file does not exist yet.
    if(APPLE)
      set(shared "@rpath/${shared}")
    endif()
    set_target_properties(astroframe::shared PROPERTIES IMPORTED_SONAME "${shared}")
  endif()

  foreach(target astroframe::astroframe astroframe::shared)
    target_include_directories(${target} INTERFACE "${include_dir}")
    target_compile_features(${target} INTERFACE cxx_std_17)
  endforeach()
endfunction()
