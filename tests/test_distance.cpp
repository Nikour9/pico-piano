// The sensor driver against a pretend sensor that can be unplugged, jammed or go quiet.
#include <cmath>
#include <cstring>

#include "check.hpp"
#include "pp/vl53l0x.hpp"

using namespace pp;

namespace {

struct FakeSensor {
    std::uint8_t regs[8][256]{};
    std::uint8_t page = 0;
    bool plugged = true, jammed = false, quiet = false, measuring = false;
    int unjams = 0, longest = 0;
    std::uint32_t now = 0, done_at = 0, next_result = 0;
    std::uint16_t mm = 250;
    std::uint8_t out[16]{};
    std::size_t outs = 0, ins = 0;

    void start(const std::uint8_t* o, std::size_t n, std::size_t in) {
        std::memcpy(out, o, n);
        outs = n, ins = in;
        longest = std::max(longest, static_cast<int>(n + in));
        done_at = now + static_cast<std::uint32_t>(n + in + 1) * 90;
    }
    void put(std::uint8_t reg, std::uint8_t v) {
        if (reg == 0xFF) { page = v & 7; return; }
        regs[page][reg] = v;
        if (page == 0 && reg == 0x00) {
            measuring = v == 0x02;
            if ((v & 1) != 0) regs[0][0x13] = 7;
            next_result = now + 20'000;
        }
        if (page == 0 && reg == 0x0B) regs[0][0x13] = 0;
        if (page == 0 && reg == 0xBF && v == 0) measuring = false;
        if (page == 7 && reg == 0x83) regs[7][0x83] = 1;
    }
    BusState poll(std::uint8_t* in) {
        if (jammed || now < done_at) return BusState::Busy;
        if (!plugged) return BusState::Failed;
        regs[0][0xC0] = 0xEE;
        regs[7][0x92] = 0x85;  // five cells, from the second group
        std::memset(&regs[0][0xB0], ins == 6 ? 0xFF : regs[0][0xB0], ins == 6 ? 6 : 0);
        if (measuring && !quiet && now >= next_result) {
            next_result = now + 20'000;
            regs[0][0x13] = 4;
            regs[0][0x14] = 11 << 3;
            regs[0][0x1E] = static_cast<std::uint8_t>(mm >> 8);
            regs[0][0x1F] = static_cast<std::uint8_t>(mm);
        }
        for (std::size_t i = 0; i < ins; ++i) in[i] = regs[page][(out[0] + i) & 0xFF];
        for (std::size_t i = 1; i < outs; ++i) put(static_cast<std::uint8_t>(out[0] + i - 1), out[i]);
        return BusState::Done;
    }
    void unjam() { ++unjams; }
};

struct Rig {
    FakeSensor sensor;
    Vl53l0x<FakeSensor> driver{sensor};
    int readings = 0;
    DistanceReading last;
    void run(double seconds) {
        for (int n = std::lround(seconds * 1e6 / 50); n > 0; --n) {
            sensor.now += 50;
            driver.update(sensor.now);
            readings += driver.take(last);
        }
    }
};

void starts_and_measures() {
    Rig r;
    r.run(0.5);
    CHECK(r.driver.frame_size() > 0 && r.driver.frame_size() <= r.driver.kFrameBytes);
    CHECK(r.driver.ready());
    CHECK(r.driver.errors() == 0 && r.driver.restarts() == 0);
    CHECK(r.last.valid && r.last.mm == 250);
    CHECK(r.sensor.longest <= 14);
    CHECK((r.sensor.regs[0][0xB1] == 0xF0) && (r.sensor.regs[0][0xB2] == 0x01));  // cells 12 to 16
    r.readings = 0;
    r.run(1);
    std::printf("%d readings in 1 s\n", r.readings);
    CHECK(r.readings >= 40);
}

void survives(bool FakeSensor::* fault, bool bad) {
    Rig r;
    r.run(0.5);
    r.sensor.*fault = bad;
    r.run(3);
    CHECK(!r.driver.ready());
    r.readings = 0;
    r.run(1);
    CHECK(r.readings == 0);
    r.sensor.*fault = !bad;
    r.run(1.5);
    CHECK(r.driver.ready());
    CHECK(r.readings > 10 && r.last.mm == 250);
}

void starts_late() {
    Rig r;
    r.sensor.plugged = false;
    r.run(3);
    CHECK(!r.driver.ready() && r.driver.restarts() > 2);
    r.sensor.plugged = true;
    r.run(1.5);
    CHECK(r.driver.ready());
}

void one_bad_transfer_is_only_a_hiccup() {
    Rig r;
    r.run(0.5);
    r.sensor.plugged = false;
    for (int i = 0; r.driver.errors() == 0 && i < 10'000; ++i) r.run(0.00005);
    r.sensor.plugged = true;
    r.run(0.5);
    CHECK(r.driver.restarts() == 0 && r.driver.ready());
}

}  // namespace

int main() {
    starts_and_measures();
    survives(&FakeSensor::plugged, false);
    survives(&FakeSensor::jammed, true);
    survives(&FakeSensor::quiet, true);
    starts_late();
    one_bad_transfer_is_only_a_hiccup();
    std::printf("%s\n", g_failures ? "FAILED" : "all passed");
    return g_failures != 0;
}
