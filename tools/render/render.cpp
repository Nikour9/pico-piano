// Plays a score through the real synth engine and writes a WAV, so a sound can be
// judged on the PC exactly as the instrument would produce it.
//
// Usage: render <organ | theremin | prisoner | bank.bin> <score.txt> <out.wav> [volume]
// Score lines: "<seconds> on <note>", "<seconds> off <note>", "<seconds> pedal <0|1>",
// "<seconds> end".
#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <fstream>
#include <iterator>
#include <sstream>
#include <string>
#include <vector>

#include "pp/synth.hpp"

using pp::SynthEvent;
using Type = SynthEvent::Type;

int main(int argc, char** argv) {
    if (argc < 4) return std::fprintf(stderr, "usage: render <organ|theremin|prisoner|bank.bin> <score.txt> <out.wav> [volume]\n"), 2;
    pp::Synth synth;
    std::vector<std::uint32_t> bank;
    const std::string sound = argv[1];
    if (sound == "theremin" || sound == "prisoner") {
        const auto id = sound == "theremin" ? pp::Sound::Theremin : pp::Sound::Prisoner;
        synth.handle({0, Type::SelectSound, static_cast<std::uint8_t>(id), 0});
    } else if (sound != "organ") {
        std::ifstream in(argv[1], std::ios::binary);
        const std::string bytes((std::istreambuf_iterator<char>(in)), {});
        bank.resize(bytes.size() / 4 + 1);
        std::memcpy(bank.data(), bytes.data(), bytes.size());
        const auto opened = pp::SampleBank::open(bank.data(), bytes.size());
        if (!opened) return std::fprintf(stderr, "not a sample bank: %s\n", argv[1]), 1;
        synth.set_piano(opened);
        synth.handle({0, Type::SelectSound, static_cast<std::uint8_t>(pp::Sound::Piano), 0});
    }
    synth.handle({0, Type::Volume, static_cast<std::uint8_t>(argc > 4 ? std::atoi(argv[4]) : 100), 0});

    struct Line { double time; SynthEvent event; bool end; };
    std::vector<Line> score;
    std::ifstream in(argv[2]);
    for (std::string text; std::getline(in, text);) {
        std::istringstream fields(text);
        double time;
        std::string what;
        int value = 0;
        if (!(fields >> time >> what)) continue;
        fields >> value;
        const Type type = what == "on" ? Type::NoteOn : what == "off" ? Type::NoteOff : Type::Pedal;
        score.push_back({time, {0, type, static_cast<std::uint8_t>(value), pp::kFromKeys}, what == "end"});
    }
    std::stable_sort(score.begin(), score.end(), [](const Line& a, const Line& b) { return a.time < b.time; });
    if (score.empty()) return std::fprintf(stderr, "empty score\n"), 1;

    std::array<std::int16_t, pp::kBlockFrames> block;
    for (int i = 0; i < 200; ++i) synth.render(block);  // let the volume settle
    std::vector<std::int16_t> audio;
    std::size_t next = 0;
    for (bool playing = true; playing;) {
        const double now = static_cast<double>(audio.size()) / pp::kSampleRate;
        for (; next < score.size() && score[next].time <= now; ++next) {
            if (score[next].end) playing = false;
            else synth.handle(score[next].event);
        }
        if (next == score.size()) playing = false;
        synth.render(block);
        audio.insert(audio.end(), block.begin(), block.end());
    }

    const auto bytes = static_cast<std::uint32_t>(audio.size() * 2);
    const std::uint32_t head[11] = {0x46464952, 36 + bytes, 0x45564157, 0x20746D66, 16, 1u | (1u << 16),
                                    pp::kSampleRate, pp::kSampleRate * 2, 2u | (16u << 16), 0x61746164, bytes};
    std::ofstream out(argv[3], std::ios::binary);
    out.write(reinterpret_cast<const char*>(head), sizeof head);
    out.write(reinterpret_cast<const char*>(audio.data()), bytes);
    const int peak = std::abs(*std::max_element(audio.begin(), audio.end(), [](int a, int b) { return std::abs(a) < std::abs(b); }));
    std::printf("%s: %.1f s, peak %d%s\n", argv[3], static_cast<double>(audio.size()) / pp::kSampleRate, peak,
                peak >= pp::Synth::kCeiling ? " (limited)" : "");
    return out ? 0 : 1;
}
