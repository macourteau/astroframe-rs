# The targets of a prebuilt package: `astroframe::astroframe` links the static library and
# `astroframe::shared` the shared one. Set CMAKE_PREFIX_PATH to the unpacked directory, then:
#
#     find_package(astroframe REQUIRED)
#     target_link_libraries(app PRIVATE astroframe::astroframe)

get_filename_component(_astroframe_root "${CMAKE_CURRENT_LIST_DIR}/../../.." ABSOLUTE)
include("${CMAKE_CURRENT_LIST_DIR}/astroframe-targets.cmake")
astroframe_add_targets("${_astroframe_root}/include" "${_astroframe_root}/lib")
unset(_astroframe_root)
