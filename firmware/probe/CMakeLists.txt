add_executable(probe main.cpp)
target_link_libraries(probe PRIVATE pp_core pico_stdlib)
target_compile_options(probe PRIVATE -Wall -Wextra)
# Tolerate slow-starting crystals, common on RP2040 clone boards.
target_compile_definitions(probe PRIVATE PICO_XOSC_STARTUP_DELAY_MULTIPLIER=64)
pico_enable_stdio_usb(probe 1)
pico_enable_stdio_uart(probe 0)  # UART0 defaults to GP0/GP1, which are matrix pins
pico_add_extra_outputs(probe)
