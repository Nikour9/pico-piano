add_executable(render render.cpp)
target_link_libraries(render PRIVATE pp_synth)
target_compile_options(render PRIVATE -Wall -Wextra)
target_link_options(render PRIVATE -static)
