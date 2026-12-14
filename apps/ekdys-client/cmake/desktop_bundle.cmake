# Shared Flutter assets and sibling Rust programs for the Linux and Windows bundles.
find_package(Python3 3.11 REQUIRED COMPONENTS Interpreter)
if(FLUTTER_TARGET_PLATFORM STREQUAL "linux-arm64")
  set(rust_target "aarch64-unknown-linux-gnu")
elseif(FLUTTER_TARGET_PLATFORM STREQUAL "linux-x64")
  set(rust_target "x86_64-unknown-linux-gnu")
elseif(FLUTTER_TARGET_PLATFORM STREQUAL "windows-x64")
  set(rust_target "x86_64-pc-windows-msvc")
else()
  message(FATAL_ERROR "Unsupported Flutter desktop target: ${FLUTTER_TARGET_PLATFORM}")
endif()

set(runtime_target_dir "${CMAKE_BINARY_DIR}/rust")
set(runtime_output "${runtime_target_dir}/${rust_target}/release")
set(runtime_programs
  "${runtime_output}/ekdys-cli${CMAKE_EXECUTABLE_SUFFIX}"
  "${runtime_output}/ekdys-worker${CMAKE_EXECUTABLE_SUFFIX}")
set(runtime_build_info "${runtime_output}/build-info.json")
set(account_bridge "${runtime_output}/${CMAKE_STATIC_LIBRARY_PREFIX}ekdys_desktop_bridge${CMAKE_STATIC_LIBRARY_SUFFIX}")
add_custom_target(ekdys_client_runtime
  COMMAND "${Python3_EXECUTABLE}" -m scripts.build.desktop_client_runtime
          --target "${rust_target}" --target-dir "${runtime_target_dir}"
  WORKING_DIRECTORY "${CMAKE_CURRENT_LIST_DIR}/../../.."
  BYPRODUCTS "${account_bridge}" ${runtime_programs} "${runtime_build_info}"
  VERBATIM)
add_dependencies(${BINARY_NAME} ekdys_client_runtime)
include("${CMAKE_CURRENT_LIST_DIR}/account_bridge.cmake")
link_account_bridge(${BINARY_NAME} "${account_bridge}")

# Replace the generated Flutter assets and install the metadata for this runtime.
set(flutter_asset_dir "flutter_assets")
install(CODE "
  file(REMOVE_RECURSE \"${INSTALL_BUNDLE_DATA_DIR}/${flutter_asset_dir}\")
  " COMPONENT Runtime)
install(DIRECTORY "${PROJECT_BUILD_DIR}/${flutter_asset_dir}"
  DESTINATION "${INSTALL_BUNDLE_DATA_DIR}" COMPONENT Runtime
  REGEX "/${flutter_asset_dir}/assets/build-info[.]json$" EXCLUDE)
install(PROGRAMS ${runtime_programs}
  DESTINATION "${CMAKE_INSTALL_PREFIX}" COMPONENT Runtime)
install(FILES "${runtime_build_info}"
  DESTINATION "${INSTALL_BUNDLE_DATA_DIR}/${flutter_asset_dir}/assets" COMPONENT Runtime)
