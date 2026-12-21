#include "pet_view.h"

#include <algorithm>
#include <array>
#include <cstdint>
#include <string_view>

#include "ble_scanner.h"
#include "pw_string/string_builder.h"

namespace tdongle {
namespace {

// ---------------------------------------------------------------------------
// Crisp 5x7 ASCII pixel font (column-major, 5 bytes per char, bit 0 = top)
// Covers printable ASCII 0x20 (' ') .. 0x7E ('~').
// ---------------------------------------------------------------------------
constexpr uint8_t kFont5x7[][5] = {
    {0x00, 0x00, 0x00, 0x00, 0x00},  // ' '
    {0x00, 0x00, 0x5F, 0x00, 0x00},  // '!'
    {0x00, 0x07, 0x00, 0x07, 0x00},  // '"'
    {0x14, 0x7F, 0x14, 0x7F, 0x14},  // '#'
    {0x24, 0x2A, 0x7F, 0x2A, 0x12},  // '$'
    {0x23, 0x13, 0x08, 0x64, 0x62},  // '%'
    {0x36, 0x49, 0x55, 0x22, 0x50},  // '&'
    {0x00, 0x05, 0x03, 0x00, 0x00},  // '\''
    {0x00, 0x1C, 0x22, 0x41, 0x00},  // '('
    {0x00, 0x41, 0x22, 0x1C, 0x00},  // ')'
    {0x14, 0x08, 0x3E, 0x08, 0x14},  // '*'
    {0x08, 0x08, 0x3E, 0x08, 0x08},  // '+'
    {0x00, 0x50, 0x30, 0x00, 0x00},  // ','
    {0x08, 0x08, 0x08, 0x08, 0x08},  // '-'
    {0x00, 0x60, 0x60, 0x00, 0x00},  // '.'
    {0x20, 0x10, 0x08, 0x04, 0x02},  // '/'
    {0x3E, 0x51, 0x49, 0x45, 0x3E},  // '0'
    {0x00, 0x42, 0x7F, 0x40, 0x00},  // '1'
    {0x42, 0x61, 0x51, 0x49, 0x46},  // '2'
    {0x21, 0x41, 0x45, 0x4B, 0x31},  // '3'
    {0x18, 0x14, 0x12, 0x7F, 0x10},  // '4'
    {0x27, 0x45, 0x45, 0x45, 0x39},  // '5'
    {0x3C, 0x4A, 0x49, 0x49, 0x30},  // '6'
    {0x01, 0x71, 0x09, 0x05, 0x03},  // '7'
    {0x36, 0x49, 0x49, 0x49, 0x36},  // '8'
    {0x06, 0x49, 0x49, 0x29, 0x1E},  // '9'
    {0x00, 0x36, 0x36, 0x00, 0x00},  // ':'
    {0x00, 0x56, 0x36, 0x00, 0x00},  // ';'
    {0x08, 0x14, 0x22, 0x41, 0x00},  // '<'
    {0x14, 0x14, 0x14, 0x14, 0x14},  // '='
    {0x00, 0x41, 0x22, 0x14, 0x08},  // '>'
    {0x02, 0x01, 0x51, 0x09, 0x06},  // '?'
    {0x32, 0x49, 0x79, 0x41, 0x3E},  // '@'
    {0x7E, 0x11, 0x11, 0x11, 0x7E},  // 'A'
    {0x7F, 0x49, 0x49, 0x49, 0x36},  // 'B'
    {0x3E, 0x41, 0x41, 0x41, 0x22},  // 'C'
    {0x7F, 0x41, 0x41, 0x22, 0x1C},  // 'D'
    {0x7F, 0x49, 0x49, 0x49, 0x41},  // 'E'
    {0x7F, 0x09, 0x09, 0x09, 0x01},  // 'F'
    {0x3E, 0x41, 0x49, 0x49, 0x7A},  // 'G'
    {0x7F, 0x08, 0x08, 0x08, 0x7F},  // 'H'
    {0x00, 0x41, 0x7F, 0x41, 0x00},  // 'I'
    {0x20, 0x40, 0x41, 0x3F, 0x01},  // 'J'
    {0x7F, 0x08, 0x14, 0x22, 0x41},  // 'K'
    {0x7F, 0x40, 0x40, 0x40, 0x40},  // 'L'
    {0x7F, 0x02, 0x0C, 0x02, 0x7F},  // 'M'
    {0x7F, 0x04, 0x08, 0x10, 0x7F},  // 'N'
    {0x3E, 0x41, 0x41, 0x41, 0x3E},  // 'O'
    {0x7F, 0x09, 0x09, 0x09, 0x06},  // 'P'
    {0x3E, 0x41, 0x51, 0x21, 0x5E},  // 'Q'
    {0x7F, 0x09, 0x19, 0x29, 0x46},  // 'R'
    {0x46, 0x49, 0x49, 0x49, 0x31},  // 'S'
    {0x01, 0x01, 0x7F, 0x01, 0x01},  // 'T'
    {0x3F, 0x40, 0x40, 0x40, 0x3F},  // 'U'
    {0x1F, 0x20, 0x40, 0x20, 0x1F},  // 'V'
    {0x3F, 0x40, 0x38, 0x40, 0x3F},  // 'W'
    {0x63, 0x14, 0x08, 0x14, 0x63},  // 'X'
    {0x07, 0x08, 0x70, 0x08, 0x07},  // 'Y'
    {0x61, 0x51, 0x49, 0x45, 0x43},  // 'Z'
    {0x00, 0x7F, 0x41, 0x41, 0x00},  // '['
    {0x02, 0x04, 0x08, 0x10, 0x20},  // '\\'
    {0x00, 0x41, 0x41, 0x7F, 0x00},  // ']'
    {0x04, 0x02, 0x01, 0x02, 0x04},  // '^'
    {0x40, 0x40, 0x40, 0x40, 0x40},  // '_'
    {0x00, 0x01, 0x02, 0x04, 0x00},  // '`'
    {0x20, 0x54, 0x54, 0x54, 0x78},  // 'a'
    {0x7F, 0x48, 0x44, 0x44, 0x38},  // 'b'
    {0x38, 0x44, 0x44, 0x44, 0x20},  // 'c'
    {0x38, 0x44, 0x44, 0x48, 0x7F},  // 'd'
    {0x38, 0x54, 0x54, 0x54, 0x18},  // 'e'
    {0x08, 0x7E, 0x09, 0x01, 0x02},  // 'f'
    {0x0C, 0x52, 0x52, 0x52, 0x3E},  // 'g'
    {0x7F, 0x08, 0x04, 0x04, 0x78},  // 'h'
    {0x00, 0x44, 0x7D, 0x40, 0x00},  // 'i'
    {0x20, 0x40, 0x44, 0x3D, 0x00},  // 'j'
    {0x7F, 0x10, 0x28, 0x44, 0x00},  // 'k'
    {0x00, 0x41, 0x7F, 0x40, 0x00},  // 'l'
    {0x7C, 0x04, 0x18, 0x04, 0x78},  // 'm'
    {0x7C, 0x08, 0x04, 0x04, 0x78},  // 'n'
    {0x38, 0x44, 0x44, 0x44, 0x38},  // 'o'
    {0x7C, 0x14, 0x14, 0x14, 0x08},  // 'p'
    {0x08, 0x14, 0x14, 0x18, 0x7C},  // 'q'
    {0x7C, 0x08, 0x04, 0x04, 0x08},  // 'r'
    {0x48, 0x54, 0x54, 0x54, 0x20},  // 's'
    {0x04, 0x3F, 0x44, 0x40, 0x20},  // 't'
    {0x3C, 0x40, 0x40, 0x20, 0x7C},  // 'u'
    {0x1C, 0x20, 0x40, 0x20, 0x1C},  // 'v'
    {0x3C, 0x40, 0x30, 0x40, 0x3C},  // 'w'
    {0x44, 0x28, 0x10, 0x28, 0x44},  // 'x'
    {0x0C, 0x50, 0x50, 0x50, 0x3C},  // 'y'
    {0x44, 0x64, 0x54, 0x4C, 0x44},  // 'z'
    {0x00, 0x08, 0x36, 0x41, 0x00},  // '{'
    {0x00, 0x00, 0x7F, 0x00, 0x00},  // '|'
    {0x00, 0x41, 0x36, 0x08, 0x00},  // '}'
    {0x10, 0x08, 0x08, 0x10, 0x08},  // '~'
};

void DrawScaledPixel(Screen& screen, int ox, int oy, int x, int y, uint16_t col) {
  screen.FillRect(ox + x * 2, oy + y * 2, 2, 2, col);
}

// ---------------------------------------------------------------------------
// 24x24 Pixel-Art Sprites (rendered at 2x = 48x48 px)
// Legend:
//   '.' transparent  'O' outline    'F' main fur    'S' stripe/ear/spot
//   'W' cream belly  'P' pink/blush 'E' dark nose/eye
// ---------------------------------------------------------------------------

constexpr std::array<const char*, 24> kKittenBase = {
    "........................",
    "....OO..........OO......",
    "...OFFO........OFFO.....",
    "...OFPO........OPFO.....",
    "...OFFPO..OO..OPFFO.....",
    "...OFFFPOOSOOOPFFFO.....",
    "....OFFFFFSFFFFFFO......",
    "...OFFFFFFSFFFFFFFO.....",
    "...OFFFFFFFFFFFFFFO.....",
    "..OOFFFFFFFFFFFFFFOO....",
    "...OFFFFFFFFFFFFFFO.....",
    "..OOFWFFFFPPFFFFWFOO....",
    "...OFPWWFFWWFFWWPFO.....",
    "....OFFFFFFFFFFFFO......",
    ".....OOFWWWWWWFOO.......",
    "....OFFWWWWWWWWFFO......",
    "....OFFWWWWWWWWFFO......",
    "....OSFWWWWWWWWFSO......",
    "....OFFWWWWWWWWFFO......",
    "....OFFFWWWWWWFFFO......",
    "....OOFWWOOOOOWFOO......",
    ".....OOWWO..OOWWO.......",
    "......OOO....OOO........",
    "........................",
};

constexpr std::array<const char*, 24> kPuppyBase = {
    "........................",
    "........................",
    "......OOOOOOOOOO........",
    "....OOFFFFFFFFFFOO......",
    "...OFFFFFFFFFFFFFFO.....",
    "..OOSSFFFFFFFFFFSSOO....",
    ".OSSSOFFFFFFFFFFOSSSO...",
    ".OSSSOFFFFFFFFFFOSSSO...",
    ".OSSSOFFFFFFFFFFOSSSO...",
    ".OSSSOFFFFFFFFFFOSSSO...",
    ".OSSSOFFFWWWWFFFOSSSO...",
    "..OSSOFFWWEEWWFFOSSO....",
    "..OSSOFFWWWWWWFFOSSO....",
    "...OO.OFPWWWWPFO.OO.....",
    "......OOFWWWWFOO........",
    ".....OFFWWWWWWFFO.......",
    ".....OFFWWWWWWFFO.......",
    ".....OFSWWWWWWFFO.......",
    ".....OFFWWWWWWFFO.......",
    ".....OFFFWWWWFFFO.......",
    ".....OOFWOOOOOWFO.......",
    "......OOWO..OOWO........",
    ".......OO....OO.........",
    "........................",
};

struct Palette {
  uint16_t outline;
  uint16_t fur;
  uint16_t accent;
  uint16_t cream;
  uint16_t pink;
  uint16_t dark;
  uint16_t sparkle;
};

constexpr Palette kKittenPalette = {
    .outline = Rgb(95, 52, 22),
    .fur = Rgb(255, 168, 65),
    .accent = Rgb(205, 98, 28),
    .cream = Rgb(255, 242, 214),
    .pink = Rgb(255, 130, 168),
    .dark = Rgb(24, 20, 32),
    .sparkle = color::kWhite,
};

constexpr Palette kPuppyPalette = {
    .outline = Rgb(78, 46, 26),
    .fur = Rgb(238, 188, 114),
    .accent = Rgb(138, 82, 42),
    .cream = Rgb(255, 244, 222),
    .pink = Rgb(255, 118, 150),
    .dark = Rgb(26, 20, 26),
    .sparkle = color::kWhite,
};

void DrawTail(Screen& screen,
              int ox,
              int oy,
              PetSpecies species,
              PetMood mood,
              uint32_t anim_tick,
              const Palette& pal) {
  const bool wag_fast = (mood == PetMood::kHappy || mood == PetMood::kExcited ||
                         mood == PetMood::kBooped);
  const bool sleeping = (mood == PetMood::kSleepy);
  const bool up = !sleeping && (wag_fast ? ((anim_tick % 2) == 0)
                                         : (((anim_tick / 3) % 2) == 0));

  if (species == PetSpecies::kKitten) {
    // Curly kitten tail on right side (cols 18..22).
    if (up) {
      DrawScaledPixel(screen, ox, oy, 18, 19, pal.outline);
      DrawScaledPixel(screen, ox, oy, 19, 18, pal.fur);
      DrawScaledPixel(screen, ox, oy, 20, 17, pal.fur);
      DrawScaledPixel(screen, ox, oy, 21, 16, pal.accent);
      DrawScaledPixel(screen, ox, oy, 21, 15, pal.fur);
      DrawScaledPixel(screen, ox, oy, 20, 14, pal.cream);
    } else {
      DrawScaledPixel(screen, ox, oy, 18, 19, pal.outline);
      DrawScaledPixel(screen, ox, oy, 19, 19, pal.fur);
      DrawScaledPixel(screen, ox, oy, 20, 18, pal.fur);
      DrawScaledPixel(screen, ox, oy, 21, 18, pal.accent);
      DrawScaledPixel(screen, ox, oy, 22, 17, pal.cream);
    }
  } else {
    // Stubby happy puppy tail on right side (cols 17..21).
    if (up) {
      DrawScaledPixel(screen, ox, oy, 17, 18, pal.fur);
      DrawScaledPixel(screen, ox, oy, 18, 17, pal.fur);
      DrawScaledPixel(screen, ox, oy, 19, 16, pal.accent);
      DrawScaledPixel(screen, ox, oy, 19, 15, pal.accent);
    } else {
      DrawScaledPixel(screen, ox, oy, 17, 19, pal.fur);
      DrawScaledPixel(screen, ox, oy, 18, 19, pal.fur);
      DrawScaledPixel(screen, ox, oy, 19, 18, pal.accent);
      DrawScaledPixel(screen, ox, oy, 20, 18, pal.accent);
    }
  }
}

void DrawEyesAndMouth(Screen& screen,
                      int ox,
                      int oy,
                      PetSpecies species,
                      PetMood mood,
                      uint32_t anim_tick,
                      const Palette& pal) {
  const bool blink = (anim_tick % 14 == 13);
  const int lx = 8;   // left eye center-ish column
  const int rx = 14;  // right eye center-ish column
  const int ey = 9;   // eye row

  if (mood == PetMood::kSleepy || blink) {
    // Closed happy/sleepy '- -' eyes.
    for (int ex : {lx, rx}) {
      DrawScaledPixel(screen, ox, oy, ex, ey + 1, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex + 1, ey + 1, pal.dark);
    }
  } else if (mood == PetMood::kHappy || mood == PetMood::kBooped) {
    // Cute '^ ^' smiling arcs.
    for (int ex : {lx, rx}) {
      DrawScaledPixel(screen, ox, oy, ex - 1, ey + 1, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex, ey, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex + 1, ey + 1, pal.dark);
    }
  } else if (mood == PetMood::kStressed) {
    // '> <' squint.
    DrawScaledPixel(screen, ox, oy, lx - 1, ey, pal.dark);
    DrawScaledPixel(screen, ox, oy, lx, ey + 1, pal.dark);
    DrawScaledPixel(screen, ox, oy, lx - 1, ey + 2, pal.dark);
    DrawScaledPixel(screen, ox, oy, rx + 1, ey, pal.dark);
    DrawScaledPixel(screen, ox, oy, rx, ey + 1, pal.dark);
    DrawScaledPixel(screen, ox, oy, rx + 1, ey + 2, pal.dark);
  } else if (mood == PetMood::kExcited) {
    // Bright sparkling star-like eyes.
    for (int ex : {lx, rx}) {
      DrawScaledPixel(screen, ox, oy, ex, ey, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex + 1, ey, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex, ey + 1, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex + 1, ey + 1, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex, ey, color::kYellow);
    }
  } else {
    // Normal bright round eyes (shift gaze slightly when curious/sniffing).
    const int gaze =
        (mood == PetMood::kSniffing && (anim_tick % 4) >= 2) ? 1 : 0;
    for (int ex : {lx, rx}) {
      DrawScaledPixel(screen, ox, oy, ex, ey, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex + 1, ey, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex, ey + 1, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex + 1, ey + 1, pal.dark);
      DrawScaledPixel(screen, ox, oy, ex + gaze, ey, pal.sparkle);
    }
  }

  // Happy puppy tongue peeks out when happy / excited / booped.
  if (species == PetSpecies::kPuppy &&
      (mood == PetMood::kHappy || mood == PetMood::kExcited ||
       mood == PetMood::kBooped)) {
    DrawScaledPixel(screen, ox, oy, 11, 13, pal.pink);
    DrawScaledPixel(screen, ox, oy, 12, 13, pal.pink);
    if ((anim_tick % 2) == 0) {
      DrawScaledPixel(screen, ox, oy, 11, 14, pal.pink);
    }
  }
}

void DrawMoodParticle(Screen& screen,
                      int px,
                      int py,
                      PetMood mood,
                      uint32_t anim_tick) {
  const int bob = (anim_tick % 2 == 0) ? 0 : -2;
  py += bob;

  switch (mood) {
    case PetMood::kHappy:
    case PetMood::kBooped: {
      // Tiny 7x6 pixel heart.
      static constexpr const char* kHeart[] = {
          ".XX.XX.",
          "XXXXXXX",
          "XXXXXXX",
          ".XXXXX.",
          "..XXX..",
          "...X...",
      };
      const uint16_t col =
          mood == PetMood::kBooped ? Rgb(255, 90, 150) : color::kRed;
      for (int r = 0; r < 6; ++r) {
        for (int c = 0; c < 7; ++c) {
          if (kHeart[r][c] == 'X') {
            screen.SetPixel(px + c, py + r, col);
          }
        }
      }
      break;
    }
    case PetMood::kExcited: {
      // Crisp 7x7 golden star.
      static constexpr const char* kStar[] = {
          "...X...",
          "...X...",
          ".XXXXX.",
          "..XXX..",
          ".XX.XX.",
          "X.....X",
      };
      for (int r = 0; r < 6; ++r) {
        for (int c = 0; c < 7; ++c) {
          if (kStar[r][c] == 'X') {
            screen.SetPixel(px + c, py + r, color::kYellow);
          }
        }
      }
      break;
    }
    case PetMood::kSniffing: {
      // Animated cyan Wi-Fi waves.
      const int phase = anim_tick % 3;
      screen.FillRect(px + 2, py + 5, 2, 2, color::kCyan);
      if (phase >= 1) {
        screen.FillRect(px + 1, py + 3, 4, 1, color::kCyan);
      }
      if (phase >= 2) {
        screen.FillRect(px, py + 1, 6, 1, color::kWhite);
      }
      break;
    }
    case PetMood::kStressed: {
      // Blue sweat drop.
      static constexpr const char* kDrop[] = {
          "..X..",
          ".XXX.",
          "XXWXX",
          "XXXXX",
          ".XXX.",
      };
      for (int r = 0; r < 5; ++r) {
        for (int c = 0; c < 5; ++c) {
          if (kDrop[r][c] == 'X') {
            screen.SetPixel(px + c, py + r, color::kCyan);
          } else if (kDrop[r][c] == 'W') {
            screen.SetPixel(px + c, py + r, color::kWhite);
          }
        }
      }
      break;
    }
    case PetMood::kSleepy: {
      DrawMiniText(screen, px - 2, py, (anim_tick % 2) ? "zZ" : "Zz",
                   Rgb(170, 140, 255));
      break;
    }
    case PetMood::kWeak: {
      DrawMiniText(screen, px, py, "?", Rgb(255, 140, 0));
      break;
    }
    case PetMood::kCurious:
    default:
      break;
  }
}

void DrawSpeechBubble(Screen& screen,
                      std::string_view line1,
                      std::string_view line2,
                      uint16_t border_col,
                      uint16_t text_col) {
  constexpr int kX = 61;
  constexpr int kY = 19;
  constexpr int kW = 97;
  constexpr int kH = 26;
  const uint16_t fill = Rgb(18, 24, 36);

  // Rounded bubble interior + border.
  screen.FillRect(kX + 1, kY + 1, kW - 2, kH - 2, fill);
  screen.FillRect(kX + 2, kY, kW - 4, 1, border_col);
  screen.FillRect(kX + 2, kY + kH - 1, kW - 4, 1, border_col);
  screen.FillRect(kX, kY + 2, 1, kH - 4, border_col);
  screen.FillRect(kX + kW - 1, kY + 2, 1, kH - 4, border_col);
  screen.SetPixel(kX + 1, kY + 1, border_col);
  screen.SetPixel(kX + kW - 2, kY + 1, border_col);
  screen.SetPixel(kX + 1, kY + kH - 2, border_col);
  screen.SetPixel(kX + kW - 2, kY + kH - 2, border_col);

  // Little speech pointer aimed left toward the pet.
  screen.FillRect(kX - 2, kY + 11, 2, 3, border_col);
  screen.SetPixel(kX - 3, kY + 12, border_col);
  screen.SetPixel(kX, kY + 12, fill);

  DrawMiniText(screen, kX + 4, kY + 4, line1.substr(0, 15), text_col);
  DrawMiniText(screen, kX + 4, kY + 14, line2.substr(0, 15), color::kWhite);
}

uint16_t MoodAccentColor(PetMood mood) {
  switch (mood) {
    case PetMood::kHappy:
      return color::kGreen;
    case PetMood::kExcited:
      return color::kYellow;
    case PetMood::kSniffing:
      return color::kCyan;
    case PetMood::kStressed:
      return color::kRed;
    case PetMood::kWeak:
      return Rgb(255, 140, 0);
    case PetMood::kSleepy:
      return Rgb(140, 100, 230);
    case PetMood::kBooped:
      return Rgb(255, 105, 165);
    case PetMood::kCurious:
    default:
      return Rgb(60, 160, 255);
  }
}

uint16_t MoodHeaderBg(PetMood mood) {
  switch (mood) {
    case PetMood::kHappy:
      return Rgb(0, 110, 45);
    case PetMood::kExcited:
      return Rgb(120, 90, 0);
    case PetMood::kSniffing:
      return Rgb(0, 95, 120);
    case PetMood::kStressed:
      return Rgb(145, 30, 20);
    case PetMood::kWeak:
      return Rgb(135, 65, 0);
    case PetMood::kSleepy:
      return Rgb(55, 35, 105);
    case PetMood::kBooped:
      return Rgb(145, 35, 90);
    case PetMood::kCurious:
    default:
      return Rgb(20, 65, 140);
  }
}

}  // namespace

void DrawMiniText(Screen& screen,
                  int x,
                  int y,
                  std::string_view text,
                  uint16_t fg) {
  for (char raw : text) {
    uint8_t c = static_cast<uint8_t>(raw);
    if (c < 0x20 || c > 0x7E) {
      c = '?';
    }
    const uint8_t* glyph = kFont5x7[c - 0x20];
    for (int col = 0; col < 5; ++col) {
      const uint8_t bits = glyph[col];
      for (int row = 0; row < 7; ++row) {
        if (bits & (1u << row)) {
          screen.SetPixel(x + col, y + row, fg);
        }
      }
    }
    x += 6;
  }
}

const char* PetMoodName(PetMood mood) {
  switch (mood) {
    case PetMood::kHappy:
      return "happy";
    case PetMood::kExcited:
      return "excited";
    case PetMood::kSniffing:
      return "sniffing";
    case PetMood::kStressed:
      return "stressed";
    case PetMood::kWeak:
      return "weak";
    case PetMood::kSleepy:
      return "sleepy";
    case PetMood::kBooped:
      return "booped";
    case PetMood::kCurious:
    default:
      return "curious";
  }
}

PetMood EvaluatePetMood(uint32_t now_ms,
                        uint32_t last_boop_ms,
                        uint32_t last_excited_ms,
                        uint32_t last_activity_ms,
                        const LinkQualityData& link,
                        const ChannelReportData& ch_rep) {
  if (last_boop_ms != 0 && (now_ms - last_boop_ms) < 2500u) {
    return PetMood::kBooped;
  }
  if (IsWifiScanActive() || IsLanScanActive() || IsBleScanActive()) {
    return PetMood::kSniffing;
  }
  if (last_excited_ms != 0 && (now_ms - last_excited_ms) < 5000u) {
    return PetMood::kExcited;
  }

  if (link.connected) {
    // Check congestion on the connected channel.
    if (ch_rep.valid && link.channel >= 1 && link.channel <= kNumChannels) {
      const auto& cs = ch_rep.channels[link.channel - 1];
      if (cs.overlap_score >= 160) {
        return PetMood::kStressed;
      }
    }
    if (link.rssi < -75) {
      return PetMood::kWeak;
    }
    return PetMood::kHappy;
  }

  // Disconnected: sleepy if idle for > 30s and RF is quiet; otherwise curious.
  if ((now_ms - last_activity_ms) > 30000u &&
      (!ch_rep.valid || ch_rep.total_aps <= 2)) {
    return PetMood::kSleepy;
  }
  if ((now_ms - last_activity_ms) > 60000u) {
    return PetMood::kSleepy;
  }
  return PetMood::kCurious;
}

led_rgb PetMoodLedColor(PetMood mood, uint32_t anim_tick) {
  // Smooth triangle breathing wave (brightness 4..26 out of 255 — gentle glow).
  const uint32_t period = (mood == PetMood::kSleepy) ? 80u
                          : (mood == PetMood::kExcited ||
                             mood == PetMood::kSniffing ||
                             mood == PetMood::kBooped)
                              ? 20u
                              : 44u;
  const uint32_t half = period / 2u;
  const uint32_t pos = anim_tick % period;
  const uint32_t ramp = pos < half ? pos : (period - pos);
  const uint32_t scale = 5u + (ramp * 23u) / half;  // 5..28

  uint8_t br = 0, bg = 0, bb = 0;
  switch (mood) {
    case PetMood::kHappy:
      br = 0; bg = 255; bb = 70;
      break;
    case PetMood::kExcited:
      br = 255; bg = 200; bb = 0;
      break;
    case PetMood::kSniffing:
      br = 0; bg = 220; bb = 255;
      break;
    case PetMood::kStressed:
      br = 255; bg = 55; bb = 0;
      break;
    case PetMood::kWeak:
      br = 255; bg = 120; bb = 0;
      break;
    case PetMood::kSleepy:
      br = 110; bg = 40; bb = 220;
      break;
    case PetMood::kBooped:
      br = 255; bg = 60; bb = 160;
      break;
    case PetMood::kCurious:
    default:
      br = 30; bg = 140; bb = 255;
      break;
  }

  return led_rgb{
      .r = static_cast<uint8_t>((uint32_t(br) * scale) / 255u),
      .g = static_cast<uint8_t>((uint32_t(bg) * scale) / 255u),
      .b = static_cast<uint8_t>((uint32_t(bb) * scale) / 255u),
  };
}

void DrawPetView(Screen& screen,
                 PetSpecies species,
                 PetMood mood,
                 uint32_t anim_tick,
                 const LinkQualityData& link,
                 const ChannelReportData& ch_rep,
                 uint32_t unique_aps_met) {
  screen.Clear(color::kBlack);

  // 1. Mood-colored header bar (y = 0..15).
  const uint16_t hdr_bg = MoodHeaderBg(mood);
  const uint16_t accent = MoodAccentColor(mood);
  screen.FillRect(0, 0, Screen::kWidth, 16, hdr_bg);

  const std::string_view pet_name =
      species == PetSpecies::kKitten ? "MOCHI" : "BISCUIT";
  pw::StringBuffer<18> hdr;
  if (link.connected) {
    hdr.Format("%-7.*s CH%-2u%3d",
               int(pet_name.size()),
               pet_name.data(),
               unsigned(link.channel),
               int(link.rssi));
  } else if (ch_rep.valid) {
    hdr.Format("%-7.*s AP:%-2u",
               int(pet_name.size()),
               pet_name.data(),
               unsigned(ch_rep.total_aps));
  } else {
    hdr.Format("%-7.*s READY", int(pet_name.size()), pet_name.data());
  }
  screen.DrawText(2, 0, hdr.view(), Font::kSmall, color::kWhite, hdr_bg);

  // 2. Animated 24x24 pixel-art sprite (scaled 2x = 48x48) on the left.
  const bool hop = (mood == PetMood::kExcited || mood == PetMood::kBooped) &&
                   ((anim_tick % 2) == 0);
  const bool breathe = (mood != PetMood::kSleepy) && (((anim_tick / 4) % 2) == 1);
  const int ox = 4;
  const int oy = 27 - (hop ? 4 : (breathe ? 1 : 0));

  const auto& sprite =
      species == PetSpecies::kKitten ? kKittenBase : kPuppyBase;
  const Palette& pal =
      species == PetSpecies::kKitten ? kKittenPalette : kPuppyPalette;

  for (int r = 0; r < 24; ++r) {
    const char* row = sprite[r];
    for (int c = 0; c < 24; ++c) {
      uint16_t col = 0;
      switch (row[c]) {
        case 'O': col = pal.outline; break;
        case 'F': col = pal.fur; break;
        case 'S': col = pal.accent; break;
        case 'W': col = pal.cream; break;
        case 'P': col = pal.pink; break;
        case 'E': col = pal.dark; break;
        default: continue;
      }
      DrawScaledPixel(screen, ox, oy, c, r, col);
    }
  }
  DrawTail(screen, ox, oy, species, mood, anim_tick, pal);
  DrawEyesAndMouth(screen, ox, oy, species, mood, anim_tick, pal);
  DrawMoodParticle(screen, 48, 20, mood, anim_tick);

  // 3. Speech bubble with live RF wisdom (x = 61..157, y = 19..45).
  pw::StringBuffer<20> line1;
  pw::StringBuffer<20> line2;
  switch (mood) {
    case PetMood::kBooped:
      line1 << (species == PetSpecies::kKitten ? "Purrrr! <3" : "Woof! <3");
      line2.Format("Met %u APs!", unsigned(unique_aps_met));
      break;
    case PetMood::kSniffing:
      line1 << (IsBleScanActive()
                    ? "Sniffing BLE.."
                    : (IsLanScanActive() ? "Sniffing LAN.." : "Sniffing RF.."));
      line2 << "Listening 2.4G";
      break;
    case PetMood::kExcited:
      line1 << "New frens!!";
      line2.Format("Seen %u BSSIDs", unsigned(unique_aps_met));
      break;
    case PetMood::kStressed:
      line1.Format("Ch%u crowded!", unsigned(link.channel));
      if (ch_rep.valid && ch_rep.best_channel != link.channel) {
        line2.Format("Try Ch %u!", unsigned(ch_rep.best_channel));
      } else {
        line2.Format("%u APs nearby", unsigned(ch_rep.total_aps));
      }
      break;
    case PetMood::kWeak:
      line1 << "Signal weak..";
      line2.Format("RSSI %d dBm", int(link.rssi));
      break;
    case PetMood::kHappy:
      line1 << (species == PetSpecies::kKitten ? "Comfy WiFi! ^.^" : "Good WiFi! ^.^");
      line2.Format("Ch%u %ddB OK", unsigned(link.channel), int(link.rssi));
      break;
    case PetMood::kSleepy:
      line1 << "zZz... quiet";
      line2 << "Press BOOT!";
      break;
    case PetMood::kCurious:
    default:
      if (ch_rep.valid) {
        line1.Format("%u APs around!", unsigned(ch_rep.total_aps));
        line2.Format("Best: Ch %u", unsigned(ch_rep.best_channel));
      } else {
        line1 << "Sniffing soon";
        line2 << "2.4GHz ready";
      }
      break;
  }
  DrawSpeechBubble(screen, line1.view(), line2.view(), accent, accent);

  // 4. Compact telemetry rows + RF health bar (x = 62..156, y = 49..77).
  const uint32_t ble_cnt = GetLastBleCount();
  pw::StringBuffer<20> stat1;
  pw::StringBuffer<20> stat2;
  if (link.connected) {
    if (ble_cnt > 0) {
      stat1.Format("AP:%-2u BLE:%-2u",
                   unsigned(ch_rep.total_aps),
                   unsigned(ble_cnt));
    } else {
      stat1.Format("MET:%-2u LAN:%-2u",
                   unsigned(unique_aps_met),
                   unsigned(link.lan_hosts_known));
    }
    if (ch_rep.valid) {
      stat2.Format("BEST:%-2u OFF:%u",
                   unsigned(ch_rep.best_channel),
                   unsigned(ch_rep.non_standard_aps));
    } else {
      stat2.Format("CH:%-2u  %ddB", unsigned(link.channel), int(link.rssi));
    }
  } else {
    if (ble_cnt > 0) {
      stat1.Format("AP:%-2u BLE:%-2u",
                   unsigned(ch_rep.total_aps),
                   unsigned(ble_cnt));
    } else {
      stat1.Format("MET:%-2u AP:%-2u",
                   unsigned(unique_aps_met),
                   unsigned(ch_rep.total_aps));
    }
    if (ch_rep.valid) {
      stat2.Format("BEST:%-2u OFF:%u",
                   unsigned(ch_rep.best_channel),
                   unsigned(ch_rep.non_standard_aps));
    } else {
      stat2 << "OFFLINE";
    }
  }
  DrawMiniText(screen, 62, 50, stat1.view(), color::kCyan);
  DrawMiniText(screen, 62, 60, stat2.view(), Rgb(180, 195, 215));

  // RF quality bar along the bottom right (y = 71..76).
  constexpr int kBarX = 62;
  constexpr int kBarY = 71;
  constexpr int kBarW = 94;
  constexpr int kBarH = 6;
  screen.FillRect(kBarX, kBarY, kBarW, kBarH, Rgb(28, 34, 44));
  int fill_pct = 50;
  uint16_t fill_col = accent;
  if (link.connected) {
    const int clamped = std::clamp<int>(link.rssi, -95, -35);
    fill_pct = ((clamped + 95) * 100) / 60;
    fill_col = link.rssi >= -65 ? color::kGreen
               : (link.rssi >= -75 ? color::kYellow : color::kRed);
  } else if (ch_rep.valid) {
    // Inverse congestion of best channel (clean air = fuller green bar).
    const int best_sc = ch_rep.channels[ch_rep.best_channel - 1].overlap_score;
    fill_pct = std::clamp(100 - best_sc / 3, 10, 100);
    fill_col = fill_pct >= 70 ? color::kGreen
               : (fill_pct >= 40 ? color::kYellow : color::kRed);
  }
  const int fill_w = (kBarW * fill_pct) / 100;
  if (fill_w > 0) {
    screen.FillRect(kBarX, kBarY, fill_w, kBarH, fill_col);
  }
}

}  // namespace tdongle
