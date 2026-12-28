add_executable(piano main.cpp audio_out.cpp key_scanner.cpp hand_sensor.cpp piano_bank.cpp usb_descriptors.cpp)
pico_generate_pio_header(piano ${CMAKE_CURRENT_LIST_DIR}/i2s.pio)
target_include_directories(piano PRIVATE ${CMAKE_CURRENT_LIST_DIR})  # tusb_config.h
target_link_libraries(piano PRIVATE
  pp_synth pico_stdlib pico_multicore pico_unique_id tinyusb_device
  hardware_flash hardware_i2c hardware_dma hardware_pio hardware_pwm hardware_watchdog hardware_clocks)
target_compile_options(piano PRIVATE $<$<COMPILE_LANGUAGE:CXX>:-Wall -Wextra>)

# Everything runs from RAM, so flash access can never delay audio or key scanning.
pico_set_binary_type(piano copy_to_ram)

target_compile_definitions(piano PRIVATE
  PICO_XOSC_STARTUP_DELAY_MULTIPLIER=64
  # 192 MHz is exactly 4000 cycles per 48 kHz sample. The chip is certified to
  # 200 MHz at 1.15 V.
  SYS_CLK_HZ=192000000
  PLL_SYS_VCO_FREQ_HZ=1536000000
  PLL_SYS_POSTDIV1=4
  PLL_SYS_POSTDIV2=2
  SYS_CLK_VREG_VOLTAGE_AUTO_ADJUST=1
  SYS_CLK_VREG_VOLTAGE_MIN=VREG_VOLTAGE_1_15)

# USB carries MIDI and our own console; UART0 would claim two matrix pins.
pico_enable_stdio_usb(piano 0)
pico_enable_stdio_uart(piano 0)
pico_add_extra_outputs(piano)
