// Saved settings: against a simulated flash chip whose power can fail at any moment.
#include <random>
#include <vector>

#include "check.hpp"
#include "pp/settings.hpp"

using namespace pp;

namespace {

struct PowerCut {};

// Behaves like the real chip: programming only clears bits, erasing sets a whole sector.
struct FakeFlash {
    std::vector<std::uint8_t> bytes = std::vector<std::uint8_t>(64 * 1024, 0xFF);
    std::vector<int> wear = std::vector<int>(16);
    int cut_after = -1;      // bytes until the power fails; -1 is never
    int stuck_from = -1, stuck_to = -1;  // worn-out bytes that no longer change
    int programs = 0;
    bool overwrote = false;

    const std::uint8_t* data() const { return bytes.data(); }
    void spend() {
        if (cut_after == 0) throw PowerCut{};
        if (cut_after > 0) --cut_after;
    }
    void program(std::uint32_t offset, const std::uint8_t* from, std::uint32_t size) {
        ++programs;
        for (std::uint32_t i = 0; i < size; ++i) {
            spend();
            const int here = static_cast<int>(offset + i);
            if (bytes[offset + i] != 0xFF) overwrote = true;
            if (here >= stuck_from && here < stuck_to) continue;
            bytes[offset + i] = static_cast<std::uint8_t>(bytes[offset + i] & from[i]);
        }
    }
    void erase(std::uint32_t offset) {
        CHECK(offset % 4096 == 0);
        ++wear[offset / 4096];
        for (std::uint32_t i = 0; i < 4096; ++i) spend(), bytes[offset + i] = 0xFF;
    }
    int erases() const {
        int n = 0;
        for (int w : wear) n += w;
        return n;
    }
};
using Store = SettingsStore<FakeFlash>;

Settings make(int volume, Sound sound) { return {static_cast<std::uint8_t>(volume), sound}; }
Settings nth(int n) { return make(n % 101, static_cast<Sound>(n / 7 % static_cast<int>(Sound::Count))); }

void remembers_the_newest() {
    FakeFlash f;
    CHECK(!Store(f).open().has_value());
    Store s(f);
    s.open();
    CHECK(s.save(make(35, Sound::Prisoner)) && s.save(make(40, Sound::Theremin)));
    CHECK(Store(f).open() == make(40, Sound::Theremin));
    CHECK(f.erases() == 0);
}

void thousands_of_saves_wear_evenly() {
    FakeFlash f;
    std::mt19937 random(1);
    int n = 0;
    for (int power_on = 0; power_on < 2000; ++power_on) {
        Store s(f);
        const auto found = s.open();
        CHECK(n == 0 ? !found.has_value() : found == nth(n));
        const int erased = f.erases();
        for (int k = static_cast<int>(random() % 41); k > 0; --k) CHECK(s.save(nth(++n)));
        CHECK(f.erases() == erased);  // never while the instrument is in use
        CHECK(s.saves() == static_cast<std::uint32_t>(n));
    }
    int least = f.wear[0], most = f.wear[0];
    for (int w : f.wear) least = std::min(least, w), most = std::max(most, w);
    std::printf("%d saves: each sector erased %d to %d times\n", n, least, most);
    CHECK(most - least <= 1 && !f.overwrote);
}

// Cuts the power at every byte of a save, and of the clean-up at the next start.
void a_power_cut_never_loses_the_settings() {
    int cuts = 0;
    for (const int before : {1, 5, 255, 256, 257, 511, 512, 4000, 4095, 4096}) {
        FakeFlash base;
        for (int n = 0; n < before;) {  // several sessions, as one cannot fill the area
            Store s(base);
            s.open();
            for (int k = 0; k < 1000 && n < before; ++k) s.save(nth(++n));
        }
        for (int cut = 0; cut <= 16; ++cut) {
            FakeFlash f = base;
            const Settings old = nth(before), fresh = make(99, old.sound);
            Store s(f);
            s.open();
            f.cut_after = cut;
            bool finished = true;
            try { s.save(fresh); } catch (PowerCut) { finished = false; }
            f.cut_after = -1;
            ++cuts;
            Store again(f);
            const auto found = again.open();
            CHECK(finished ? found == fresh : (found == old || found == fresh));
            CHECK(again.save(make(1, Sound::Organ)) && Store(f).open() == make(1, Sound::Organ));
            CHECK(!f.overwrote);
        }
        for (int cut = 0; cut < 4096 * 16; cut += 997) {
            FakeFlash f = base;
            f.cut_after = cut;
            try { Store(f).open(); } catch (PowerCut) { ++cuts; }
            f.cut_after = -1;
            CHECK(Store(f).open() == nth(before));
        }
    }
    std::printf("%d power cuts survived\n", cuts);
}

void rubbish_and_damage_are_ignored() {
    std::mt19937 random(2);
    FakeFlash f;
    for (auto& b : f.bytes) b = static_cast<std::uint8_t>(random());
    Store s(f);
    CHECK(!s.open().has_value() && f.erases() == 16);
    CHECK(s.save(make(20, Sound::Organ)) && s.save(make(30, Sound::Piano)));
    for (int bit = 0; bit < 128; ++bit) {  // any single wrong bit in the newest: use the one before
        FakeFlash g = f;
        g.bytes[static_cast<std::size_t>(16 + bit / 8)] ^= static_cast<std::uint8_t>(1 << bit % 8);
        CHECK(Store(g).open() == make(20, Sound::Organ));
    }
}

void worn_out_spots_are_skipped() {
    FakeFlash f;
    f.stuck_from = 16, f.stuck_to = 40;  // the second and third records
    Store s(f);
    s.open();
    CHECK(s.save(make(10, Sound::Organ)) && s.save(make(20, Sound::Organ)));
    CHECK(Store(f).open() == make(20, Sound::Organ));

    FakeFlash dead;
    dead.stuck_from = 0, dead.stuck_to = 64 * 1024;
    Store d(dead);
    d.open();
    CHECK(!d.save(make(10, Sound::Organ)) && dead.programs == 3);  // gives up, no endless loop
}

void a_full_area_refuses_until_restart() {
    FakeFlash f;
    Store s(f);
    s.open();
    int n = 0;
    while (s.save(nth(n + 1))) ++n;
    CHECK(n == 4096 && s.room() == 0 && f.erases() == 0);
    Store again(f);
    CHECK(again.open() == nth(n) && again.room() >= 3840 && again.save(make(3, Sound::Piano)));
    CHECK(Store(f).open() == make(3, Sound::Piano));
}

void saves_once_the_player_has_settled() {
    const Settings start = make(50, Sound::Piano);
    SaveTimer t(start);
    std::uint32_t now = 0xFFFFFF00u;  // the clock wraps during this test
    CHECK(!t.due(now));
    for (int v = 55; v <= 70; v += 5) {
        t.want(make(v, Sound::Piano), now);
        now += 300'000;
        CHECK(!t.due(now));
    }
    now += 700'000;
    CHECK(t.due(now) && t.wanted() == make(70, Sound::Piano));
    now += 0xFFFF0000u;  // over an hour of waiting for silence
    CHECK(t.due(now));
    t.done(true);
    CHECK(!t.due(now) && t.stored() == make(70, Sound::Piano));
    t.want(make(75, Sound::Piano), now), t.want(make(70, Sound::Piano), now);  // there and back
    CHECK(!t.due(now + 2'000'000));
    t.want(make(80, Sound::Piano), now);
    now += 2'000'000;
    CHECK(t.due(now));
    t.done(false);
    CHECK(!t.due(now + 2'000'000) && t.stored() == make(70, Sound::Piano));
}

}  // namespace

int main() {
    remembers_the_newest();
    thousands_of_saves_wear_evenly();
    a_power_cut_never_loses_the_settings();
    rubbish_and_damage_are_ignored();
    worn_out_spots_are_skipped();
    a_full_area_refuses_until_restart();
    saves_once_the_player_has_settled();
    std::printf("%s\n", g_failures ? "FAILED" : "all passed");
    return g_failures != 0;
}
