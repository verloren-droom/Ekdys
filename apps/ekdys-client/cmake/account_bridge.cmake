function(link_account_bridge target bridge)
  target_link_libraries(${target} PRIVATE "${bridge}")
  if(WIN32)
    target_link_libraries(${target} PRIVATE ws2_32 userenv bcrypt ntdll crypt32
      secur32 ncrypt iphlpapi powrprof runtimeobject wer)
  else()
    target_link_libraries(${target} PRIVATE ${CMAKE_DL_LIBS} pthread m)
  endif()
endfunction()
