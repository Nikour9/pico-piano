cmake_minimum_required(VERSION 3.25)

# One source tree, two builds: "host" runs the portable core on the PC,
# "firmware" cross-compiles for the RP2040. Pick one with a CMake preset.
set(PP_TARGET "host" CACHE STRING "host or firmware")

if(PP_TARGET STREQUAL "firmware")
  include("${PICO_SDK_PATH}/pico_sdk_init.cmake")
endif()

project(pico_piano C CXX ASM)
set(CMAKE_C_STANDARD 11)
set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
set(CMAKE_CXX_EXTENSIONS OFF)

add_library(pp_core INTERFACE)
target_include_directories(pp_core INTERFACE core/include)

add_library(pp_synth INTERFACE)
target_sources(pp_synth INTERFACE core/src/synth.cpp)
target_link_libraries(pp_synth INTERFACE pp_core)

if(PP_TARGET STREQUAL "firmware")
  pico_sdk_init()
  add_subdirectory(firmware/probe)
  add_subdirectory(firmware/piano)
else()
  enable_testing()
  add_subdirectory(tests)
  add_subdirectory(tools/render)
endif()
