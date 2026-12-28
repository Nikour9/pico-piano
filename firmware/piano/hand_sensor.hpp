// The VL53L0X above the keys, on I2C1. Runs on core 0 without ever waiting.
#pragma once
#include "pp/vl53l0x.hpp"

namespace hand_sensor {

struct Health {
    bool ready;
    std::uint32_t errors;
    std::uint32_t restarts;
};

void start();
// Moves the conversation with the sensor along. True when `reading` is new.
bool poll(std::uint32_t now_us, pp::DistanceReading& reading);
Health health();

}  // namespace hand_sensor
