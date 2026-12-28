#include "hand_sensor.hpp"

#include "hardware/gpio.h"
#include "hardware/i2c.h"
#include "pico/time.h"
#include "pp/board.hpp"

namespace hand_sensor {
namespace {

constexpr std::uint8_t kAddress = 0x29;
constexpr unsigned kBusHz = 100'000;

// Whole transfers fit the controller's 16-entry queues, so one call hands over all the
// work and no interrupt or DMA is needed.
class I2cBus {
public:
    void begin() {
        i2c_init(i2c1, kBusHz);
        hw().enable = 0;
        hw().tar = kAddress;
        hw().enable = 1;
        for (unsigned pin : {pp::board::kSdaPin, pp::board::kSclPin}) {
            gpio_set_function(pin, GPIO_FUNC_I2C);
            gpio_pull_up(pin);
        }
    }
    void start(const std::uint8_t* out, std::size_t out_count, std::size_t in_count) {
        (void)hw().clr_intr;
        while (hw().rxflr != 0) (void)hw().data_cmd;
        in_count_ = in_count;
        for (std::size_t i = 0; i < out_count; ++i)
            hw().data_cmd = out[i] | (in_count == 0 && i + 1 == out_count ? I2C_IC_DATA_CMD_STOP_BITS : 0u);
        for (std::size_t i = 0; i < in_count; ++i)
            hw().data_cmd = I2C_IC_DATA_CMD_CMD_BITS | (i == 0 ? I2C_IC_DATA_CMD_RESTART_BITS : 0u) |
                            (i + 1 == in_count ? I2C_IC_DATA_CMD_STOP_BITS : 0u);
    }
    pp::BusState poll(std::uint8_t* in) {
        const std::uint32_t flags = hw().raw_intr_stat;
        if ((flags & I2C_IC_RAW_INTR_STAT_TX_ABRT_BITS) != 0) {
            (void)hw().clr_tx_abrt;
            return pp::BusState::Failed;
        }
        if ((flags & I2C_IC_RAW_INTR_STAT_STOP_DET_BITS) == 0) return pp::BusState::Busy;
        if (hw().rxflr != in_count_) return pp::BusState::Failed;
        for (std::size_t i = 0; i < in_count_; ++i) in[i] = static_cast<std::uint8_t>(hw().data_cmd);
        return pp::BusState::Done;
    }
    // A sensor cut off in the middle of a byte can hold the data wire low. Clocking it nine
    // times lets it finish. Takes about 0.1 ms and only happens after an error.
    void unjam() {
        i2c_deinit(i2c1);
        for (unsigned pin : {pp::board::kSdaPin, pp::board::kSclPin}) {
            gpio_init(pin);  // input; driving it means pulling low
            gpio_pull_up(pin);
        }
        for (int i = 0; i < 9; ++i) {
            gpio_set_dir(pp::board::kSclPin, GPIO_OUT);
            busy_wait_us_32(5);
            gpio_set_dir(pp::board::kSclPin, GPIO_IN);
            busy_wait_us_32(5);
        }
        gpio_set_dir(pp::board::kSdaPin, GPIO_OUT);  // and a stop condition
        busy_wait_us_32(5);
        gpio_set_dir(pp::board::kSdaPin, GPIO_IN);
        begin();
    }

private:
    static i2c_hw_t& hw() { return *i2c1_hw; }
    std::size_t in_count_ = 0;
};

I2cBus g_bus;
pp::Vl53l0x<I2cBus> g_sensor{g_bus};

}  // namespace

void start() { g_bus.begin(); }

bool poll(std::uint32_t now_us, pp::DistanceReading& reading) {
    g_sensor.update(now_us);
    return g_sensor.take(reading);
}

Health health() { return {g_sensor.ready(), g_sensor.errors(), g_sensor.restarts()}; }

}  // namespace hand_sensor
