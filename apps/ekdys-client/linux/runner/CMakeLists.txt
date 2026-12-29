cmake_minimum_required(VERSION 3.13)
project(runner LANGUAGES CXX)

# Define the application target. To change its name, change BINARY_NAME in the
# top-level CMakeLists.txt, not the value here, or `flutter run` will no longer
# work.
#
# Any new source files that you add to the application should be added here.
add_executable(${BINARY_NAME}
  "main.cc"
  "ekdys_application.cc"
  "../../desktop/account_worker.cc"
  "../../desktop/account_email.cc"
  "account_window.cc"
  "account_transport.cc"
  "attachment_clipboard.cc"
  "client_notifications.cc"
  "desktop_tray.cc"
  "device_access.cc"
  "review_document.cc"
  "file_drop.cc"
  "keyboard_presence.cc"
  "launch_at_login.cc"
  "saved_account.cc"
  "sidebar_button.cc"
  "workspace_windows.cc"
  "${FLUTTER_MANAGED_DIR}/generated_plugin_registrant.cc"
)

# Apply the standard set of build settings. This can be removed for applications
# that need different build settings.
apply_standard_settings(${BINARY_NAME})
target_compile_features(${BINARY_NAME} PRIVATE cxx_std_17)
target_link_options(${BINARY_NAME} PRIVATE "$<$<CONFIG:Release>:-Wl,--gc-sections,--strip-all>")

# Add preprocessor definitions for the application ID.
add_definitions(-DAPPLICATION_ID="${APPLICATION_ID}")

# Add dependency libraries. Add any application-specific dependencies here.
target_link_libraries(${BINARY_NAME} PRIVATE flutter)
target_link_libraries(${BINARY_NAME} PRIVATE PkgConfig::GTK)
pkg_check_modules(EPOXY REQUIRED IMPORTED_TARGET epoxy)
target_link_libraries(${BINARY_NAME} PRIVATE PkgConfig::EPOXY)

pkg_check_modules(GSTREAMER QUIET IMPORTED_TARGET gstreamer-app-1.0 gstreamer-video-1.0)
if(GSTREAMER_FOUND)
  target_sources(${BINARY_NAME} PRIVATE "local_media.cc" "media_texture.cc")
  target_compile_definitions(${BINARY_NAME} PRIVATE EKDYS_GSTREAMER)
  target_link_libraries(${BINARY_NAME} PRIVATE PkgConfig::GSTREAMER)
endif()

pkg_check_modules(LIBSECRET QUIET IMPORTED_TARGET libsecret-1)
if(LIBSECRET_FOUND)
  target_compile_definitions(${BINARY_NAME} PRIVATE EKDYS_LIBSECRET)
  target_link_libraries(${BINARY_NAME} PRIVATE PkgConfig::LIBSECRET)
endif()

# Compile against the tray API without making it a startup dependency.
pkg_check_modules(APPINDICATOR QUIET IMPORTED_TARGET ayatana-appindicator3-0.1)
if(APPINDICATOR_FOUND)
  target_compile_definitions(${BINARY_NAME} PRIVATE EKDYS_AYATANA)
else()
  pkg_check_modules(APPINDICATOR QUIET IMPORTED_TARGET appindicator3-0.1)
endif()
if(APPINDICATOR_FOUND)
  target_compile_definitions(${BINARY_NAME} PRIVATE EKDYS_APPINDICATOR)
  target_include_directories(${BINARY_NAME} PRIVATE ${APPINDICATOR_INCLUDE_DIRS})
  pkg_check_modules(GMODULE REQUIRED IMPORTED_TARGET gmodule-2.0)
  target_link_libraries(${BINARY_NAME} PRIVATE PkgConfig::GMODULE)
endif()

target_include_directories(${BINARY_NAME} PRIVATE "${CMAKE_SOURCE_DIR}")
