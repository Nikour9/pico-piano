#include "check.hpp"
#include "pp/contact_probe.hpp"

using namespace pp;

namespace {

std::size_t index_of(unsigned pin) {
    for (std::size_t i = 0; i < board::kMatrixPins.size(); ++i)
        if (board::kMatrixPins[i] == pin) return i;
    return 0;
}

ContactFrame frame_of(std::initializer_list<std::pair<unsigned, unsigned>> closed) {
    ContactFrame f{};
    for (auto [d, s] : closed) f[index_of(d)] |= 1u << s;
    return f;
}

// Feeds frames 600 us apart, like the real scan.
struct Rig {
    ContactProbe probe;
    std::uint32_t now;
    int episodes = 0;
    Episode last{};
    explicit Rig(std::uint32_t start = 1000) : now(start) {}
    void feed(const ContactFrame& f, int scans) {
        while (scans-- > 0) {
            if (probe.update(f, now)) {
                ++episodes;
                last = probe.episode();
            }
            now += 600;
        }
    }
};

const ContactFrame kOpen{};

void one_press_is_one_episode() {
    Rig r;
    r.feed(frame_of({{21, 22}}), 100);
    CHECK(r.probe.active());
    CHECK(r.episodes == 0);
    r.feed(kOpen, 40);
    CHECK(r.episodes == 1);
    CHECK(r.last.count == 1);
    CHECK(r.last.contacts[0].driven == 21 && r.last.contacts[0].sensed == 22);
    CHECK(r.last.duration_us == 99u * 600u);
    r.feed(kOpen, 100);
    CHECK(r.episodes == 1);
}

void glitch_is_ignored() {
    Rig r;
    for (int i = 0; i < 20; ++i) {
        r.feed(frame_of({{21, 22}}), ContactProbe::kConfirmScans - 1);
        r.feed(kOpen, 1);
    }
    r.feed(kOpen, 100);
    CHECK(r.episodes == 0);
}

void bounce_stays_one_episode() {
    Rig r;
    const auto key = frame_of({{0, 7}});
    r.feed(key, 5);
    r.feed(kOpen, 4);
    r.feed(key, 50);
    r.feed(kOpen, 3);
    r.feed(key, 2);
    r.feed(kOpen, 40);
    CHECK(r.episodes == 1);
    CHECK(r.last.count == 1);
}

void second_contact_is_timed() {
    Rig r;
    r.feed(frame_of({{0, 7}}), 10);
    r.feed(frame_of({{0, 7}, {0, 14}}), 50);
    r.feed(kOpen, 40);
    CHECK(r.episodes == 1);
    CHECK(r.last.count == 2);
    CHECK(r.last.contacts[1].sensed == 14);
    CHECK(r.last.contacts[1].delay_us == 6000);
}

void separate_presses_are_separate() {
    Rig r;
    for (int i = 0; i < 49; ++i) {
        r.feed(frame_of({{0, 7}}), 20);
        r.feed(kOpen, 40);
    }
    CHECK(r.episodes == 49);
}

void baseline_short_is_masked() {
    Rig r;
    const auto stuck = frame_of({{12, 14}});
    r.probe.set_baseline(stuck);
    r.feed(stuck, 100);
    CHECK(!r.probe.active());
    r.feed(frame_of({{12, 14}, {21, 22}}), 20);
    r.feed(stuck, 40);
    CHECK(r.episodes == 1);
    CHECK(r.last.count == 1);
}

void overflow_is_reported() {
    Rig r;
    ContactFrame f{};
    f[0] = board::kMatrixMask & ~1u;
    r.feed(f, 20);
    r.feed(kOpen, 40);
    CHECK(r.episodes == 1);
    CHECK(r.last.count == Episode::kMaxContacts);
    CHECK(r.last.overflow);
}

void survives_timer_wrap() {
    Rig r(0xFFFFFFFFu - 3000u);
    r.feed(frame_of({{21, 22}}), 50);
    r.feed(kOpen, 40);
    CHECK(r.episodes == 1);
    CHECK(r.last.duration_us == 49u * 600u);
}

}  // namespace

int main() {
    one_press_is_one_episode();
    glitch_is_ignored();
    bounce_stays_one_episode();
    second_contact_is_timed();
    separate_presses_are_separate();
    baseline_short_is_masked();
    overflow_is_reported();
    survives_timer_wrap();
    std::printf("%s\n", g_failures ? "FAILED" : "all passed");
    return g_failures != 0;
}
