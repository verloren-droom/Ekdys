cmake_minimum_required(VERSION 3.16)
project(ekdys_desktop_account_transport LANGUAGES CXX)
enable_testing()

get_filename_component(root "${CMAKE_CURRENT_SOURCE_DIR}/../../../.." ABSOLUTE)
set(client "${root}/apps/ekdys-client")
set(probe "${CMAKE_CURRENT_BINARY_DIR}/probe")
set(bundle "${CMAKE_CURRENT_BINARY_DIR}/installed")
set(EKDYS_INSTALLED_CLI "" CACHE FILEPATH "Path to the built bundle's CLI")
option(EKDYS_GIO_HOST_TEST "Exercise the GLib adapter on a POSIX development host" OFF)
option(EKDYS_TEST_SECRET_SERVICE "Test Linux credentials against a temporary Secret Service" OFF)

if(WIN32)
  add_library(account_transport STATIC
    "${client}/windows/runner/account_transport.cpp"
    "${client}/windows/runner/cli_process.cpp")
  target_compile_definitions(account_transport PRIVATE NOMINMAX UNICODE _UNICODE)
  target_link_libraries(account_transport PRIVATE advapi32 ole32)
elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux" OR EKDYS_GIO_HOST_TEST)
  find_package(PkgConfig REQUIRED)
  pkg_check_modules(GIO REQUIRED IMPORTED_TARGET gio-2.0)
  add_library(account_transport STATIC "${client}/linux/runner/account_transport.cc")
  target_link_libraries(account_transport PRIVATE PkgConfig::GIO)
  if(EKDYS_GIO_HOST_TEST AND APPLE)
    # macOS's socketpair lacks this flag. Linux always uses the atomic flag.
    target_compile_definitions(account_transport PRIVATE SOCK_CLOEXEC=0)
  endif()
else()
  message(FATAL_ERROR "This fixture verifies Linux and Windows account transports")
endif()
target_compile_features(account_transport PUBLIC cxx_std_17)
if(MSVC)
  target_compile_options(account_transport PRIVATE /W4 /WX /wd4100)
else()
  target_compile_options(account_transport PRIVATE -Wall -Wextra -Werror)
endif()

function(test_binary target source directory name)
  add_executable(${target} "${source}")
  set_target_properties(${target} PROPERTIES OUTPUT_NAME "${name}"
    RUNTIME_OUTPUT_DIRECTORY "${directory}/$<0:>")
endfunction()

test_binary(account_transport_fixture transport_child.cc "${probe}" ekdys-cli)
if(WIN32)
  target_link_libraries(account_transport_fixture PRIVATE ws2_32)
endif()
test_binary(account_transport_test transport.cc "${probe}" account-transport-test)
target_include_directories(account_transport_test PRIVATE "${root}")
target_link_libraries(account_transport_test PRIVATE account_transport)
add_dependencies(account_transport_test account_transport_fixture)
add_test(NAME account_transport COMMAND "$<TARGET_FILE:account_transport_test>" transport)
set_tests_properties(account_transport PROPERTIES TIMEOUT 15)

if(WIN32 OR EKDYS_TEST_SECRET_SERVICE)
  find_package(Python3 REQUIRED COMPONENTS Interpreter)
  test_binary(saved_account_test saved_account.cc "${probe}" saved-account-test)
  target_compile_features(saved_account_test PRIVATE cxx_std_17)
  target_include_directories(saved_account_test PRIVATE "${root}")
  if(WIN32)
    set(credential_mode windows)
    string(RANDOM LENGTH 16 ALPHABET 0123456789abcdef credential_slot)
    target_compile_definitions(saved_account_test PRIVATE
      NOMINMAX "EKDYS_TEST_ACCOUNT_STORE_SUFFIX=L\"-${credential_slot}\"")
    target_sources(saved_account_test PRIVATE "${client}/windows/runner/saved_account.cpp")
    target_link_libraries(saved_account_test PRIVATE advapi32)
  else()
    set(credential_mode linux)
    pkg_check_modules(LIBSECRET REQUIRED IMPORTED_TARGET libsecret-1)
    target_compile_definitions(saved_account_test PRIVATE EKDYS_LIBSECRET)
    target_sources(saved_account_test PRIVATE "${client}/linux/runner/saved_account.cc")
    target_link_libraries(saved_account_test PRIVATE PkgConfig::LIBSECRET)
  endif()
  add_test(NAME saved_account COMMAND "${Python3_EXECUTABLE}"
    "${CMAKE_CURRENT_SOURCE_DIR}/saved_account.py" "${credential_mode}"
    "$<TARGET_FILE:saved_account_test>")
  set_tests_properties(saved_account PROPERTIES TIMEOUT 40)
endif()

if(EKDYS_INSTALLED_CLI)
  if(NOT IS_ABSOLUTE "${EKDYS_INSTALLED_CLI}" OR NOT EXISTS "${EKDYS_INSTALLED_CLI}")
    message(FATAL_ERROR "Expected absolute EKDYS_INSTALLED_CLI path")
  endif()
  file(MAKE_DIRECTORY "${bundle}")
  add_test(NAME account_transport_installed
    COMMAND "${bundle}/account-transport-test${CMAKE_EXECUTABLE_SUFFIX}" installed)
  set_tests_properties(account_transport_installed PROPERTIES TIMEOUT 5)
  add_custom_target(stage_installed_account_transport ALL
    COMMAND "${CMAKE_COMMAND}" -E copy_if_different
            "$<TARGET_FILE:account_transport_test>" "${bundle}/"
    COMMAND "${CMAKE_COMMAND}" -E copy_if_different "${EKDYS_INSTALLED_CLI}"
            "${bundle}/ekdys-cli${CMAKE_EXECUTABLE_SUFFIX}"
    DEPENDS account_transport_test
    VERBATIM)
endif()

if(EKDYS_ACCOUNT_BRIDGE)
  include("${client}/cmake/account_bridge.cmake")
  test_binary(account_worker_test worker.cc "${bundle}" account-worker-test)
  target_include_directories(account_worker_test PRIVATE "${client}/desktop")
  target_sources(account_worker_test PRIVATE "${client}/desktop/account_worker.cc"
    "${client}/desktop/account_email.cc")
  target_link_libraries(account_worker_test PRIVATE account_transport)
  link_account_bridge(account_worker_test "${EKDYS_ACCOUNT_BRIDGE}")
  if(APPLE)
    target_link_libraries(account_worker_test PRIVATE "-framework Security" "-framework CoreFoundation")
  endif()
  add_dependencies(account_worker_test stage_installed_account_transport)
  get_filename_component(install_dir "${EKDYS_INSTALLED_CLI}" DIRECTORY)
  set(receipt "data/flutter_assets/assets/build-info.json")
  configure_file("${install_dir}/${receipt}" "${bundle}/${receipt}" COPYONLY)
endif()
