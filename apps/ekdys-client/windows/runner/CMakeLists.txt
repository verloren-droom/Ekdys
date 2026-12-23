cmake_minimum_required(VERSION 3.14)
project(runner LANGUAGES CXX)

# Define the application target. To change its name, change BINARY_NAME in the
# top-level CMakeLists.txt, not the value here, or `flutter run` will no longer
# work.
#
# Any new source files that you add to the application should be added here.
add_executable(${BINARY_NAME} WIN32
  "../../desktop/account_worker.cc"
  "../../desktop/account_email.cc"
  "account_window.cpp"
  "account_transport.cpp"
  "clipboard.cpp"
  "device_access.cpp"
  "review_document.cpp"
  "cli_process.cpp"
  "flutter_window.cpp"
  "launch_at_login.cpp"
  "local_media.cpp"
  "media_stream.cpp"
  "media_texture.cpp"
  "desktop_tray.cpp"
  "file_drop.cpp"
  "keyboard_presence.cpp"
  "plugin_runtime.cpp"
  "saved_account.cpp"
  "sidebar_button.cpp"
  "main.cpp"
  "utf8.cpp"
  "win32_window.cpp"
  "workspace_windows.cpp"
  "${FLUTTER_MANAGED_DIR}/generated_plugin_registrant.cc"
  "Runner.rc"
  "runner.exe.manifest"
)

# Apply the standard set of build settings. This can be removed for applications
# that need different build settings.
apply_standard_settings(${BINARY_NAME})
target_compile_features(${BINARY_NAME} PRIVATE cxx_std_20)

# Add preprocessor definitions for the build version.
target_compile_definitions(${BINARY_NAME} PRIVATE "FLUTTER_VERSION=\"${FLUTTER_VERSION}\"")
target_compile_definitions(${BINARY_NAME} PRIVATE "FLUTTER_VERSION_MAJOR=${FLUTTER_VERSION_MAJOR}")
target_compile_definitions(${BINARY_NAME} PRIVATE "FLUTTER_VERSION_MINOR=${FLUTTER_VERSION_MINOR}")
target_compile_definitions(${BINARY_NAME} PRIVATE "FLUTTER_VERSION_PATCH=${FLUTTER_VERSION_PATCH}")
target_compile_definitions(${BINARY_NAME} PRIVATE "FLUTTER_VERSION_BUILD=${FLUTTER_VERSION_BUILD}")

# Disable Windows macros that collide with C++ standard library functions.
target_compile_definitions(${BINARY_NAME} PRIVATE "NOMINMAX")

# Add dependency libraries and include directories. Add any application-specific
# dependencies here.
target_link_libraries(${BINARY_NAME} PRIVATE flutter flutter_wrapper_plugin)
target_link_libraries(${BINARY_NAME} PRIVATE "advapi32.lib" "dwmapi.lib" "comctl32.lib" "uxtheme.lib")
target_link_libraries(${BINARY_NAME} PRIVATE "shell32.lib" "ole32.lib" "uuid.lib" "setupapi.lib")
target_link_libraries(${BINARY_NAME} PRIVATE "windowsapp.lib" "d3d11.lib")
target_include_directories(${BINARY_NAME} PRIVATE "${CMAKE_SOURCE_DIR}")

# Run the Flutter tool portions of the build. This must not be removed.
add_dependencies(${BINARY_NAME} flutter_assemble)

# Explicit CI targets only. Never install test code or fixtures in the bundle.
add_executable(sidebar_icon_test EXCLUDE_FROM_ALL "../../test/windows/sidebar_icon_test.cpp")
apply_standard_settings(sidebar_icon_test)
target_include_directories(sidebar_icon_test PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}")

add_executable(media_stream_test EXCLUDE_FROM_ALL
  "../../test/windows/media_stream_test.cpp" "media_stream.cpp")
apply_standard_settings(media_stream_test)
target_compile_features(media_stream_test PRIVATE cxx_std_20)
target_compile_definitions(media_stream_test PRIVATE NOMINMAX)
target_include_directories(media_stream_test PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}")
target_link_libraries(media_stream_test PRIVATE flutter flutter_wrapper_plugin
  windowsapp mfplat mfreadwrite mfuuid)
