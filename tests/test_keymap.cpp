// Checks the key map against the presses recorded on the real instrument.
#include <cstdlib>
#include <fstream>
#include <set>
#include <string>

#include "check.hpp"
#include "pp/keymap.hpp"

using namespace pp;

int main(int argc, char** argv) {
    if (argc != 2) return 2;
    std::ifstream in(argv[1]);
    std::size_t key = 0;
    for (std::string line; std::getline(in, line) && key < board::kKeyCount;) {
        if (line.rfind("EP ", 0) != 0) continue;
        unsigned row = 0, col = 0;
        const auto colon = line.find(':');
        CHECK(colon != std::string::npos);
        CHECK(std::sscanf(line.c_str() + colon + 1, " %u>%u@", &row, &col) == 2);
        CHECK(line.find('>') == line.rfind('>'));  // exactly one contact per key
        const auto expected = keymap::position(key);
        if (row != expected.row || col != expected.col) {
            std::printf("key %u: measured %u>%u, map says %u>%u\n", static_cast<unsigned>(key + 1),
                        row, col, expected.row, expected.col);
            ++g_failures;
        }
        ++key;
    }
    CHECK(key == board::kKeyCount);

    std::set<std::pair<int, int>> unique;
    for (std::size_t k = 0; k < board::kKeyCount; ++k) {
        const auto p = keymap::position(k);
        unique.insert({p.row, p.col});
        CHECK((board::kMatrixMask >> p.row) & 1u);
        CHECK((board::kMatrixMask >> p.col) & 1u);
    }
    CHECK(unique.size() == board::kKeyCount);
    CHECK(keymap::note(0) == 36 && keymap::note(board::kKeyCount - 1) == 84);

    std::printf("%s\n", g_failures ? "FAILED" : "all passed");
    return g_failures != 0;
}
