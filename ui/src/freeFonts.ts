/** A free SoundFont Settings → Free sounds recommends. The app never
 * downloads these itself (links can move): it shows where to get each
 * one and how to add it. Sources and licenses: assets/soundfonts.md. */
export const FREE_FONTS: {
  name: string;
  what: string;
  size: string;
  license: string;
  credit: string;
  url: string;
  steps: string;
}[] = [
  {
    name: "MuseScore General",
    what: "A full General MIDI set: 128 instruments plus drum kits.",
    size: "215 MB",
    license: "MIT",
    credit:
      "FluidR3 by Frank Wen; FluidR3Mono by Michael Cowgill; MuseScore_General by S. Christian Collins; Temple Blocks by Ethan Winer; Drumline Cymbals by Michael Schorsch",
    url: "https://ftp.osuosl.org/pub/musescore/soundfont/MuseScore_General/",
    steps: "Download MuseScore_General.sf2 from this page.",
  },
  {
    name: "YDP Grand Piano",
    what: "A Yamaha Disklavier Pro grand piano.",
    size: "37 MB download, 118 MB unpacked",
    license: "CC-BY 3.0",
    credit:
      "FreePats project, from the Zenph Studios Yamaha Disklavier Pro samples for OLPC",
    url: "https://freepats.zenvoid.org/Piano/acoustic-grand-piano.html",
    steps: "Download the YDP Grand Piano SF2 file and unpack it (it is a .tar.bz2).",
  },
];
