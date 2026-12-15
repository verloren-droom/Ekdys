cmake_policy(SET CMP0057 NEW)

# Treat plugins loaded by name as roots too. Only prune toolset-owned DLLs.
file(GLOB binaries "${bundle}/*.exe" "${bundle}/*.dll")
foreach(library IN LISTS redistributables)
  get_filename_component(name "${library}" NAME)
  list(REMOVE_ITEM binaries "${bundle}/${name}")
endforeach()

# LINK reports both ordinary and delayed imports. Follow transitive imports
# using the selected toolset, even when a different CRT is on the host PATH.
while(binaries)
  execute_process(COMMAND "${linker}" /dump /dependents ${binaries}
    RESULT_VARIABLE status OUTPUT_VARIABLE report)
  if(NOT status STREQUAL "0")
    message(FATAL_ERROR "Failed to inspect Windows runtime dependencies: ${report}")
  endif()
  string(TOLOWER "${report}" report)
  string(REGEX MATCHALL "[a-z0-9_.-]+[.]dll" imports "${report}")
  set(binaries)
  foreach(library IN LISTS redistributables)
    get_filename_component(name "${library}" NAME)
    string(TOLOWER "${name}" name)
    if(name IN_LIST imports)
      list(APPEND binaries "${library}")
    endif()
  endforeach()
  if(binaries)
    file(INSTALL DESTINATION "${bundle}" TYPE PROGRAM FILES ${binaries})
    list(REMOVE_ITEM redistributables ${binaries})
  endif()
endwhile()

# Clear leftovers from earlier builds in this configuration's output folder.
foreach(library IN LISTS redistributables)
  get_filename_component(name "${library}" NAME)
  file(REMOVE "${bundle}/${name}")
endforeach()
