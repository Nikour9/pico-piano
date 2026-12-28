// USB identity: one MIDI port plus a serial console.
#include <cstddef>
#include <cstdint>

#include "pico/unique_id.h"
#include "tusb.h"

namespace {

// pid.codes test ID: fine for a one-off instrument, not for distribution.
constexpr std::uint16_t kVendor = 0x1209;
constexpr std::uint16_t kProduct = 0x0001;

enum : std::uint8_t { kItfCdc, kItfCdcData, kItfMidi, kItfMidiStreaming, kItfCount };
enum : std::uint8_t { kStrLanguage, kStrMaker, kStrProduct, kStrSerial, kStrConsole };

const tusb_desc_device_t kDevice = {
    .bLength = sizeof(tusb_desc_device_t),
    .bDescriptorType = TUSB_DESC_DEVICE,
    .bcdUSB = 0x0200,
    .bDeviceClass = TUSB_CLASS_MISC,
    .bDeviceSubClass = MISC_SUBCLASS_COMMON,
    .bDeviceProtocol = MISC_PROTOCOL_IAD,
    .bMaxPacketSize0 = CFG_TUD_ENDPOINT0_SIZE,
    .idVendor = kVendor,
    .idProduct = kProduct,
    .bcdDevice = 0x0100,
    .iManufacturer = kStrMaker,
    .iProduct = kStrProduct,
    .iSerialNumber = kStrSerial,
    .bNumConfigurations = 1,
};

constexpr std::uint16_t kConfigLength = TUD_CONFIG_DESC_LEN + TUD_CDC_DESC_LEN + TUD_MIDI_DESC_LEN;
const std::uint8_t kConfig[] = {
    TUD_CONFIG_DESCRIPTOR(1, kItfCount, 0, kConfigLength, 0, 250),
    TUD_CDC_DESCRIPTOR(kItfCdc, kStrConsole, 0x81, 8, 0x02, 0x82, 64),
    TUD_MIDI_DESCRIPTOR(kItfMidi, kStrProduct, 0x03, 0x83, 64),
};
static_assert(sizeof kConfig == kConfigLength);

}  // namespace

extern "C" {

const std::uint8_t* tud_descriptor_device_cb() { return reinterpret_cast<const std::uint8_t*>(&kDevice); }
const std::uint8_t* tud_descriptor_configuration_cb(std::uint8_t) { return kConfig; }

const std::uint16_t* tud_descriptor_string_cb(std::uint8_t index, std::uint16_t) {
    static std::uint16_t reply[33];
    char serial[2 * PICO_UNIQUE_BOARD_ID_SIZE_BYTES + 1];
    const char* text = nullptr;
    switch (index) {
        case kStrLanguage:
            reply[0] = (TUSB_DESC_STRING << 8) | 4;
            reply[1] = 0x0409;
            return reply;
        case kStrMaker: text = "pico-piano"; break;
        case kStrProduct: text = "MT-68 Piano"; break;
        case kStrSerial:
            pico_get_unique_board_id_string(serial, sizeof serial);
            text = serial;
            break;
        case kStrConsole: text = "MT-68 Console"; break;
        default: return nullptr;
    }
    std::size_t n = 0;
    for (; text[n] != '\0' && n < 32; ++n) reply[n + 1] = static_cast<std::uint8_t>(text[n]);
    reply[0] = static_cast<std::uint16_t>((TUSB_DESC_STRING << 8) | (2 * n + 2));
    return reply;
}

}  // extern "C"
