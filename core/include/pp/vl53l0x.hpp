// VL53L0X distance sensor driver that never waits.
//
// The whole conversation with the sensor is one coroutine, so it reads top to bottom, but
// each step only starts a short bus transfer and returns. A missing, stuck or unplugged
// sensor therefore costs the caller nothing: the driver resets the bus and tries again.
//
// The start-up sequence and its unexplained register values are ST's, as published in
// their API and in Pololu's VL53L0X library.
//
// Bus must provide:
//   void start(const std::uint8_t* out, std::size_t out_count, std::size_t in_count);
//   BusState poll(std::uint8_t* in);   // fills `in` when it returns Done
//   void unjam();                      // abort, free the wires, be ready for start()
// Transfers are at most kMaxTransfer bytes in total.
#pragma once
#include <algorithm>
#include <array>
#include <coroutine>
#include <cstddef>
#include <cstdint>
#include <exception>
#include <new>

namespace pp {

enum class BusState : std::uint8_t { Busy, Done, Failed };

struct DistanceReading {
    std::uint32_t time_us = 0;
    std::uint16_t mm = 0;
    bool valid = false;           // the sensor trusts this distance
    std::uint8_t status = 0;      // its reason; 11 is good
    std::uint16_t signal = 0;     // returned light, 1/128 million counts per second
};

template <typename Bus>
class Vl53l0x {
public:
    static constexpr std::size_t kMaxTransfer = 14;
    static constexpr std::uint32_t kBudgetUs = 20'000;       // time per measurement, the sensor's minimum
    static constexpr std::uint32_t kTransferUs = 10'000;     // no transfer may take longer
    static constexpr std::uint32_t kSilenceUs = 150'000;     // longest gap between measurements
    static constexpr std::uint32_t kRetryUs = 500'000;
    static constexpr int kMaxErrorsInRow = 3;

    explicit Vl53l0x(Bus& bus) : bus_(bus) { script_ = run().handle; }
    Vl53l0x(const Vl53l0x&) = delete;
    Vl53l0x& operator=(const Vl53l0x&) = delete;
    ~Vl53l0x() { if (script_) script_.destroy(); }

    // Call often. Takes microseconds.
    void update(std::uint32_t now_us) {
        now_ = now_us;
        if (!script_) return;
        if (transferring_) {
            const BusState state = bus_.poll(in_.data());
            if (state == BusState::Busy) {
                if (now_ - since_ < kTransferUs) return;
                bus_.unjam();
            }
            transferring_ = false;
            if (state != BusState::Done) failed_ = true, ++errors_;
        } else if (now_ - since_ < delay_us_) {
            return;
        }
        script_.resume();
    }

    // The newest measurement, once.
    bool take(DistanceReading& reading) {
        if (!fresh_) return false;
        fresh_ = false;
        reading = reading_;
        return true;
    }

    bool ready() const { return ready_; }
    std::uint32_t errors() const { return errors_; }
    std::uint32_t restarts() const { return restarts_; }
    std::size_t frame_size() const { return frame_size_; }  // must be within kFrameBytes, or nothing runs
    static constexpr std::size_t kFrameBytes = 4096;

private:
    struct Script {
        struct promise_type {
            // The coroutine lives inside the driver object: no heap.
            static void* operator new(std::size_t size, Vl53l0x& self) noexcept {
                self.frame_size_ = size;
                return size <= sizeof self.frame_ ? self.frame_ : nullptr;
            }
            static void operator delete(void*, std::size_t) {}
            static Script get_return_object_on_allocation_failure() { return {}; }
            Script get_return_object() { return {std::coroutine_handle<promise_type>::from_promise(*this)}; }
            std::suspend_always initial_suspend() noexcept { return {}; }
            std::suspend_always final_suspend() noexcept { return {}; }
            void return_void() {}
            void unhandled_exception() { std::terminate(); }
        };
        std::coroutine_handle<promise_type> handle{};
    };

    // After a failure every further transfer is skipped, so the script only has to check
    // failed_ at the points where it matters.
    struct Transfer {
        Vl53l0x& self;
        std::array<std::uint8_t, 7> out;
        std::uint8_t out_count, in_count;
        bool await_ready() const { return self.failed_; }
        void await_suspend(std::coroutine_handle<>) {
            self.transferring_ = true;
            self.since_ = self.now_;
            self.bus_.start(out.data(), out_count, in_count);
        }
        void await_resume() const {}
    };
    struct Sleep {
        Vl53l0x& self;
        std::uint32_t us;
        bool await_ready() const { return false; }
        void await_suspend(std::coroutine_handle<>) {
            self.since_ = self.now_;
            self.delay_us_ = us;
        }
        void await_resume() const {}
    };

    static constexpr std::uint8_t lo(std::uint32_t v) { return static_cast<std::uint8_t>(v); }
    static constexpr std::uint8_t hi(std::uint32_t v) { return static_cast<std::uint8_t>(v >> 8); }
    Transfer write(std::uint8_t reg, std::uint32_t value) { return {*this, {reg, lo(value)}, 2, 0}; }
    Transfer write16(std::uint8_t reg, std::uint32_t value) { return {*this, {reg, hi(value), lo(value)}, 3, 0}; }
    Transfer read(std::uint8_t reg, std::uint8_t count) { return {*this, {reg}, 1, count}; }
    Sleep sleep(std::uint32_t us) { return {*this, us}; }
    std::uint16_t word(std::size_t i) const { return static_cast<std::uint16_t>(in_[i] << 8 | in_[i + 1]); }

    // The sensor counts its timeouts in periods of its laser clock.
    static std::uint32_t period_ns(std::uint32_t clocks) { return (2304 * clocks * 1655 + 500) / 1000; }
    static std::uint32_t to_us(std::uint32_t periods, std::uint32_t clocks) {
        return (periods * period_ns(clocks) + 500) / 1000;
    }
    static std::uint32_t to_periods(std::uint32_t us, std::uint32_t clocks) {
        return (us * 1000 + period_ns(clocks) / 2) / period_ns(clocks);
    }
    static std::uint32_t decode_timeout(std::uint32_t v) { return ((v & 0xFF) << (v >> 8)) + 1; }
    static std::uint32_t encode_timeout(std::uint32_t periods) {
        std::uint32_t value = periods > 0 ? periods - 1 : 0, shift = 0;
        for (; value > 0xFF; value >>= 1) ++shift;
        return shift << 8 | value;
    }

    struct Setting { std::uint8_t reg, value; };
    static constexpr Setting kOpenStop[] = {{0x88, 0x00}, {0x80, 0x01}, {0xFF, 0x01}, {0x00, 0x00}};
    static constexpr Setting kCloseStop[] = {{0x00, 0x01}, {0xFF, 0x00}, {0x80, 0x00}};
    static constexpr Setting kOpenSpad[] = {{0x80, 0x01}, {0xFF, 0x01}, {0x00, 0x00}, {0xFF, 0x06}};
    static constexpr Setting kAskSpad[] = {{0xFF, 0x07}, {0x81, 0x01}, {0x80, 0x01}, {0x94, 0x6B}, {0x83, 0x00}};
    static constexpr Setting kSpadSetup[] = {{0xFF, 0x01}, {0x4F, 0x00}, {0x4E, 0x2C}, {0xFF, 0x00}, {0xB6, 0xB4}};
    static constexpr Setting kTuning[] = {
        {0xFF, 0x01}, {0x00, 0x00}, {0xFF, 0x00}, {0x09, 0x00}, {0x10, 0x00}, {0x11, 0x00}, {0x24, 0x01}, {0x25, 0xFF},
        {0x75, 0x00}, {0xFF, 0x01}, {0x4E, 0x2C}, {0x48, 0x00}, {0x30, 0x20}, {0xFF, 0x00}, {0x30, 0x09}, {0x54, 0x00},
        {0x31, 0x04}, {0x32, 0x03}, {0x40, 0x83}, {0x46, 0x25}, {0x60, 0x00}, {0x27, 0x00}, {0x50, 0x06}, {0x51, 0x00},
        {0x52, 0x96}, {0x56, 0x08}, {0x57, 0x30}, {0x61, 0x00}, {0x62, 0x00}, {0x64, 0x00}, {0x65, 0x00}, {0x66, 0xA0},
        {0xFF, 0x01}, {0x22, 0x32}, {0x47, 0x14}, {0x49, 0xFF}, {0x4A, 0x00}, {0xFF, 0x00}, {0x7A, 0x0A}, {0x7B, 0x00},
        {0x78, 0x21}, {0xFF, 0x01}, {0x23, 0x34}, {0x42, 0x00}, {0x44, 0xFF}, {0x45, 0x26}, {0x46, 0x05}, {0x40, 0x40},
        {0x0E, 0x06}, {0x20, 0x1A}, {0x43, 0x40}, {0xFF, 0x00}, {0x34, 0x03}, {0x35, 0x44}, {0xFF, 0x01}, {0x31, 0x04},
        {0x4B, 0x09}, {0x4C, 0x05}, {0x4D, 0x04}, {0xFF, 0x00}, {0x44, 0x00}, {0x45, 0x20}, {0x47, 0x08}, {0x48, 0x28},
        {0x67, 0x00}, {0x70, 0x04}, {0x71, 0x01}, {0x72, 0xFE}, {0x76, 0x00}, {0x77, 0x00}, {0xFF, 0x01}, {0x0D, 0x01},
        {0xFF, 0x00}, {0x80, 0x01}, {0x01, 0xF8}, {0xFF, 0x01}, {0x8E, 0x01}, {0x00, 0x01}, {0xFF, 0x00}, {0x80, 0x00}};

    Script run() {
        while (true) {
            failed_ = false;

            // Reset, in case it was still measuring from before a restart of this board.
            co_await write(0xBF, 0x00);
            co_await sleep(2'000);
            co_await write(0xBF, 0x01);
            co_await sleep(5'000);
            co_await read(0xC0, 1);
            if (!failed_ && in_[0] != 0xEE) failed_ = true;  // some other chip

            co_await read(0x89, 1);  // 2.8 V bus levels
            co_await write(0x89, in_[0] | 0x01u);
            for (const Setting s : kOpenStop) co_await write(s.reg, s.value);
            co_await read(0x91, 1);
            const std::uint8_t stop_value = in_[0];
            for (const Setting s : kCloseStop) co_await write(s.reg, s.value);
            co_await read(0x60, 1);
            co_await write(0x60, in_[0] | 0x12u);
            co_await write16(0x44, 32);  // least signal accepted: 0.25 million counts per second
            co_await write(0x01, 0xFF);

            // Which of its detector cells are the good ones.
            for (const Setting s : kOpenSpad) co_await write(s.reg, s.value);
            co_await read(0x83, 1);
            co_await write(0x83, in_[0] | 0x04u);
            for (const Setting s : kAskSpad) co_await write(s.reg, s.value);
            in_[0] = 0;
            for (int tries = 0; in_[0] == 0 && !failed_; ++tries) {
                if (tries == 100) failed_ = true;
                co_await sleep(1'000);
                co_await read(0x83, 1);
            }
            co_await write(0x83, 0x01);
            co_await read(0x92, 1);
            const std::uint8_t cells_wanted = in_[0] & 0x7F;
            const std::uint8_t first_cell = (in_[0] & 0x80) != 0 ? 12 : 0;
            co_await write(0x81, 0x00);
            co_await write(0xFF, 0x06);
            co_await read(0x83, 1);
            co_await write(0x83, in_[0] & ~0x04u);
            co_await write(0xFF, 0x01);
            for (const Setting s : kCloseStop) co_await write(s.reg, s.value);

            co_await read(0xB0, 6);
            {
                Transfer cells{*this, {0xB0}, 7, 0};
                std::uint8_t enabled = 0;
                for (std::uint8_t i = 0; i < 48; ++i) {
                    const auto bit = static_cast<std::uint8_t>(1u << (i % 8));
                    if (i < first_cell || enabled == cells_wanted || (in_[i / 8] & bit) == 0) continue;
                    cells.out[1u + i / 8] |= bit;
                    ++enabled;
                }
                for (const Setting s : kSpadSetup) co_await write(s.reg, s.value);
                co_await cells;
            }

            for (const Setting s : kTuning) co_await write(s.reg, s.value);
            co_await write(0x0A, 0x04);  // flag every new measurement
            co_await read(0x84, 1);
            co_await write(0x84, in_[0] & ~0x10u);
            co_await write(0x0B, 0x01);
            co_await write(0x01, 0xE8);  // skip the two optional checks

            // Give the main measurement whatever the other steps leave of the time budget.
            co_await read(0x50, 1);
            const std::uint32_t pre_clocks = (in_[0] + 1u) * 2;
            co_await read(0x70, 1);
            const std::uint32_t final_clocks = (in_[0] + 1u) * 2;
            co_await read(0x46, 1);
            const std::uint32_t check_us = to_us(in_[0] + 1u, pre_clocks);
            co_await read(0x51, 2);
            const std::uint32_t pre_periods = failed_ ? 0 : decode_timeout(word(0));
            const std::uint32_t used_us =
                1910 + 960 + 2 * (check_us + 690) + to_us(pre_periods, pre_clocks) + 660 + 550;
            if (!failed_ && used_us >= kBudgetUs) failed_ = true;
            co_await write16(0x71, failed_ ? 0 : encode_timeout(to_periods(kBudgetUs - used_us, final_clocks) + pre_periods));

            // Two self-calibrations.
            for (const Setting s : {Setting{0x01, 0x41}, Setting{0x02, 0x01}}) {
                co_await write(0x01, s.reg);
                co_await write(0x00, s.value);
                in_[0] = 0;
                for (int tries = 0; (in_[0] & 7) == 0 && !failed_; ++tries) {
                    if (tries == 100) failed_ = true;
                    co_await sleep(1'000);
                    co_await read(0x13, 1);
                }
                co_await write(0x0B, 0x01);
                co_await write(0x00, 0x00);
            }
            co_await write(0x01, 0xE8);

            // Measure continuously.
            for (const Setting s : {Setting{0x80, 0x01}, Setting{0xFF, 0x01}, Setting{0x00, 0x00}})
                co_await write(s.reg, s.value);
            co_await write(0x91, stop_value);
            for (const Setting s : kCloseStop) co_await write(s.reg, s.value);
            co_await write(0x00, 0x02);

            ready_ = !failed_;
            std::uint32_t last_us = now_;
            for (int errors = 0; ready_;) {
                co_await read(0x13, 13);  // "new" flag and the whole result together
                if (!failed_ && (in_[0] & 7) != 0) {
                    reading_ = {.time_us = now_, .mm = word(11),
                                .status = static_cast<std::uint8_t>((in_[1] >> 3) & 0x0F), .signal = word(7)};
                    reading_.valid = reading_.status == 11 && reading_.mm < 8000;
                    fresh_ = true;
                    last_us = now_;
                    errors = 0;
                    co_await write(0x0B, 0x01);
                    co_await sleep(kBudgetUs * 3 / 4);
                } else {
                    co_await sleep(1'000);
                }
                if (failed_) {
                    failed_ = false;
                    bus_.unjam();
                    if (++errors >= kMaxErrorsInRow) break;
                }
                if (now_ - last_us > kSilenceUs) break;
            }
            ready_ = false;
            ++restarts_;
            bus_.unjam();
            co_await sleep(kRetryUs);
        }
    }

    Bus& bus_;
    std::uint32_t now_ = 0;
    std::uint32_t since_ = 0;
    std::uint32_t delay_us_ = 0;
    bool transferring_ = false;
    bool failed_ = false;
    bool ready_ = false;
    bool fresh_ = false;
    std::uint32_t errors_ = 0;
    std::uint32_t restarts_ = 0;
    std::array<std::uint8_t, kMaxTransfer> in_{};
    DistanceReading reading_{};
    std::size_t frame_size_ = 0;
    std::coroutine_handle<typename Script::promise_type> script_{};
    alignas(std::max_align_t) std::byte frame_[kFrameBytes];
};

}  // namespace pp
