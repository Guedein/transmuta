# Transmuta

<img src="icon.png" alt="A crucible of gold turns stone into diamond" width="160">

**English** | [Français](LISEZMOI.md)

**Alchemy for [Horizon](https://github.com/horizon-rust/horizon) (Minecraft Java 26.4.1).** Turn items into EMC, and EMC
into the items you have learned.

Transmuta is an unofficial port of the MIT-licensed code of [ProjectE](https://github.com/sinkillerj/ProjectE)
(Copyright (c) 2020 Sin Tachikawa and the ProjectE team), itself a remake of Equivalent Exchange 2 by x3n0ph0b3. **It is
not made, endorsed or supported by the ProjectE team: report its problems here, never to them.** The licence is kept
unchanged in [LICENSE](LICENSE), and [NOTICE](NOTICE) says what was taken from the original. Its pictures are its own.

Since 1.2.0 it also has the fuels, the matters, the stars, the collectors, the relays, the power flowers, the
EMC links, the pipes and the machines of [Project Expansion](https://github.com/DonovanDMC/ProjectExpansion) (MIT, Copyright (c) 2025 Donovan_DMC), whose author
did not make this mod and does not support it either.

It is a WebAssembly mod: the same `transmuta.hmod` runs on macOS, Windows and Linux.

## What it does

- **EMC**: items show their value in their tooltip. Values come from data files and from the game's recipes.
- **Transmutation Table and Tablet**: burn an item to learn it and gain its EMC, then make it again. Your EMC and what
  you learned are saved with you and kept when you die.
- **Philosopher's Stone**: changes blocks in the world, opens a crafting grid anywhere and makes the alchemical fuels.
- **Machines**: collectors, relays, Energy Condensers MK1 to MK3, Alchemical Chest,
  Dark and Red Matter Furnaces, Dark Matter Pedestal.
- **Gear**: dark and red matter tools that dig wider as they charge, dark matter, red matter and gem armour.
- **Trinkets**: rings, amulets, stones, Klein Stars, sixteen Alchemical Bags, the Gem of Eternal Density, the Watch of
  Flowing Time, the Repair Talisman, the Mercurial Eye, Divining Rods, Novas and the Interdiction Torch.
- **For the end of the game**: twelve more fuels and twelve more matters, from magenta to fading, and eighteen bigger
  stars (Magnum, Colossal and Gargantuan), the last of which holds 3.5 quintillion EMC. Sixteen collectors and
  sixteen relays, each six times stronger than the one before.
- **EMC by itself**: power flowers send you EMC while the area they stand in is loaded, and EMC links burn what hoppers bring and sell you, or
  your hoppers and pipes, the item you choose. A Compact Sun multiplies a flower or a collector by 40.
- **EMC networks**: five EMC storages, pipes with five upgrades, and a wrench to set their sides. Ianthium, a new ore, and the
  refinery that turns it into ingots. The Energy Condenser MK3, a larger and faster MK2, and an interface for the networks of
  other mods.
- **Extras**: endless fuel and steak paid in EMC, a book that shares what you know, an upgrader for machines already placed,
  the Alchemical Collection enchantment, your EMC on screen, and a lock (Alt + click) for items you want to keep.
- **Travel and storage**: four Alchemical Books take you to the places you saved, for EMC. Sixteen coloured chests open your
  Alchemical Bags, for you and for your hoppers. The Arcane Transmutation Table and Tablet have a crafting grid beside the table.
- **Commands** for operators, under `/transmuta`, and fourteen settings in Options > Mods.

Default keys: V charge, B mode, R projectile, C extra function. Change them in Options > Controls.

**On a server**, the mod must be installed on the server too: it does nothing where the server does not have it.

## A bug, a problem, an idea?

**[Tell me here](https://github.com/Guedein/transmuta/issues/new/choose)**, in English or in French. Don't hold back: no report is too small, and it doesn't have to be
perfect. Say what you did and what happened, with a picture or a video if you can. Opinions, good or bad, are welcome too.

You need a free GitHub account. The Issues button of Transmuta, in the game's list of mods, opens the same place.

## Differences from the original

The port follows ProjectE's own code, which was read for it; Horizon's porting guide asks not to read it, so this port
departs from the guide there. It was written with the help of an AI, Claude.

What was played in the game, and with which version, is in [PORT.md](PORT.md) with the evidence of each row.

- Values: B1, B2, B3, B9 use ProjectE's data. B4, B5, B8 come from a mapper written without
  reading ProjectE's: some items may get a different value from ProjectE. B6: filled buckets are a
  bucket plus their fluid. B7: values that depend on item components (goat horns, potions) are skipped.
  B12: worn tools are worth their remaining durability. B249, B250: copper is worth as much at any age, and a honeycomb
  more once waxed; a dyed shulker box or bundle is worth the plain one and its dye. B251: the tall flowers and mud have the
  value ProjectE means for them, which its own files no longer give in this version of the game.
- Tooltip: B10, B11, B13 as ProjectE; B14 "Learned/Unlearned" shows while Shift is held, or always by a setting.
  B15: the server sends the values to the players.
- Items and blocks: B16, B17 use ProjectE's recipes; B28 the textures are not ProjectE's: the table, the stone
  and the dusts have this port's own drawings.
- Table: B18, B19, B20, B21, B24 as described above. B22: every learned item is in one list with a search, three
  orders, a filter and a scroll bar, not on pages of sixteen. B23: the screen is our own: a crucible to learn and burn, eight
  pinned items, a socket that keeps a Klein Star, and a place to forget an item. B200, B202, B204, B205: the clicks
  on it and the worth of a full box follow ProjectE's code. B203: a hopper can put a box that holds a thing without
  a value into a condenser or a relay, where it stays unburnt; ProjectE's refuse it.
- B207: when a player's EMC and learned items can't be read, the table refuses the click and leaves the save as it
  is, rather than start again from nothing.
- B201: the item that opened a screen has a padlock on its slot. When it leaves the hand, the table closes at once
  and the screens of the bags, the gem and the eye at the next click, where ProjectE's all close at once.
- B29: the recipe book shows the two recipes, unlocked as in ProjectE (glowstone dust or the stone).
- B30: Horizon nightly-2026-12-13 forgets a single-player host's mod data when it saves. Until a fixed
  Horizon is out, this port also keeps a copy of each player's EMC and learned items in the world's own
  data and brings it back when the world is reopened.
- The Philosopher's Stone transmutes the block it is used on (sneak for the other result), from
  ProjectE's own world transmutation files. Charge (V) widens the area and
  Change Mode (B) picks Cube, Panel or Line (B35, B36).
- B37: in the area, only blocks of the clicked kind change.
- B38: the keys default to V and B, and the stone's charge and mode are kept per player until the game
  closes, not on the stone itself.
- B33: the new block keeps the properties it shares with the old one (a log keeps its axis).
- B34: the transmutation plays a Minecraft sound, not ProjectE's.
- B39, B40, B41: the three covalence dusts, with ProjectE's recipes, their EMC from those recipes and our own
  textures.
- B43: holding the stone, the Extra Function key (C by default) opens a crafting grid anywhere.
- B44: a Transmuta tab in the creative inventory, with this port's items so far.
- B45: the stone's tooltip shows its mode and key. B46, B47: the blocks it would change are outlined
  and the block they would become shows in the top left corner. B48: the outline pulses by a setting. B252: it draws only
  what can be seen of it.
- B49: the chest recipe is not yet played. B51: the chest is our own drawing.
- B52: on Horizon the chest's loot table dropped nothing, so the mod adds the block's item itself
  when a player breaks the chest or the table.
- B53, B54, B55: the Energy Condenser works one item per tick, its screen is our own,
  and its recipe is not yet played.
- B56, B57, B58, B59, B60: the Energy Collector MK1 and Anti-Matter Relay MK1 are not yet played; their
  numbers (4 EMC a second, 10,000 and 100,000 stored, 64 EMC a tick) come from watching ProjectE,
  and the slots of their screens are our own.
- B61, B62, B63: the fuels, dark and red matter and their blocks are not yet played. B65: their drawings are our own.
- B64, B67, B68, B70 to B77: the dark matter tools. The charge, the pickaxe's modes, its ore vein and
  the hammer, the sword, the shears and the axe were played; the matter blocks were not. B64, B67 and B68
  follow ProjectE's code.
  B70: the charge sounds are vanilla's. B71: their pictures were made by this port's author. B72: the pickaxe's
  mode shows in the action bar. B73: a big power takes a few ticks to finish.
  B74: the sword's area attack plays vanilla sounds. B75: the sheared drops fall by each mob, and the
  young sheep has a natural colour. B76: copper chests and golem statues are not scraped around.
  B77: the charged sword does not sweep wider.
- B80: the armour's icons were made by this port's author and the worn armour is our own drawing.
- B81, B82, B83, B84, B85, B86: the red matter tools and armour follow
  ProjectE's code. Their pictures are the dark matter ones in red; the katar and the morning
  star are our own drawings.
- B87: a power's drops come down in one pile, with a vanilla sound and without ProjectE's smoke.
- B90: a bag takes in what is picked up with a Black Hole Band; the Void Ring comes later.
- B92: the bags and the tablet are our own drawings.
- B93, B94, B95, B96, B97, B98, B99, B100, B101: the Iron Band, the Black Hole Band and the Evertide and
  Volcanite Amulets follow ProjectE's code; B101, crafting with an amulet, is not played yet. B97: a bag takes an item a moment
  before the player would touch it. B98: the amulets fill cauldrons, not other mods' tanks, and
  pour only where a bucket could. B100: a shot makes at most four sounds a tick, and one
  that leaves the world by the top does change the weather; aimed up, it keeps its speed to get there from the ground. B102: the pictures were made by this port's author and the
  sounds are vanilla's. B103: on a pedestal, see below.
- B104, B105, B106, B107, B108, B109, B110, B111, B112, B113: the Ignition Ring, the Zero Ring, the Harvest
  Goddess Band and Archangel's Smite follow ProjectE's code; what was played is in PORT.md. B104: a right click
  on nothing also turns the Ignition Ring and the band on and off, and the game says it on screen. B105: their EMC is taken 64
  at a time. B107 and B108: a click and the ball of fire put fire beside the block, where ProjectE's code misses
  it. B109 and B111: work on many blocks is spread over some ticks. B110: glow lichen and plants newer than
  ProjectE's version are not picked. B113: an explosion can push the arrows. B114: the pictures were made by this port's author and the sounds are vanilla's. B115: on a pedestal, see below.
- B116, B117, B118, B119: Swiftwolf's Rending Gale follows ProjectE's code. B116: its EMC is
  taken 64 at a time. B117: flight is the player's own ability, so a world opened without the mod keeps it until
  the game mode changes. B119: the lightning does not name the player as its cause. B120: the pictures were made by
  this port's author and the sounds are vanilla's. B121: on a pedestal, see below.
- B122: the mod draws the shots itself, always in full light, so that they fly straight on the screen.
- B123, B124, B125, B126, B127: the Watch of Flowing Time follows ProjectE's code; its recipe and B126 are not played yet. B125:
  it hurries furnaces, brewing stands, hoppers, campfires, spawners and the mod's own machines, not beehives,
  conduits or other mods' machines. B126: the blocks around are looked at over four ticks. B128: the pictures were
  made by this port's author and the sounds are vanilla's. B129: on a pedestal, see below.
- B131: the Gem of Eternal Density never eats itself. B135: the pictures were made by this port's author and the screen is our own.
- B138: the Void Ring teleports onto or in front of the block looked at, where there is room, not inside it. B139: on a pedestal, see below. B140: the pictures were made by this port's author.
- B145: the Ring of Arcana's row of
  fire spreads over ten ticks. B147: the pictures were made by this port's author, one for the ring when it is off.
- B150: the Mind
  Stone never loses experience. B151: on a pedestal, see below. B152: the pictures were made by this port's author and the sounds are vanilla's.
- B157: hoppers do not
  reach the relay's charging slot. B158: at the table, two
  buttons empty and fill the star of the socket, where ProjectE has slots that do it. B159: the pictures were made by this port's author. B160: the right click that fills a star in
  ProjectE's development builds is left out.
- B161: the Repair Talisman also mends the item of a swinging hand, which does not disturb a dig in Horizon,
  and shows no cooldown veil. B162: on a pedestal, see below. B164: the Mercurial Eye's two classic modes and
  its pillar are left out. B166: it says what it lacks, and opens its screen when
  that is the star or the block. B167: the pictures were made by this port's author, the eye's screen
  is our own and the sounds are vanilla's.
- B66, B168, B169, B170: the alchemical fuels and the matter furnaces follow ProjectE's code and are
  not played yet. B171: a furnace with nothing to smelt keeps its EMC,
  where ProjectE's burns it and blinks. B173: what neither smelts nor burns stays in the chest above a furnace, where ProjectE's takes
  it and stops. B174: the pictures were made by this port's author, and the screens are our own.
- B176, B179, B180, B181, B182, B185: the other ways to light the novas, the Destruction Catalyst, the two
  lenses and the Divining Rods follow ProjectE's code and are not played yet. B177: the drops of a nova blast are
  brought to one place just after it. B178: at most four novas blow up in one tick. B183: a rod's highest value is
  called Max EMC, where ProjectE says Second Max EMC. B184: the first rod looks 3 or 16 blocks far, where ProjectE's
  gets stuck on a third range that does not work. B186: the pictures were made by this port's author and the sounds are vanilla's.
  B187: a redstone signal passes through the two novas.
- The Energy Collectors and Anti-Matter Relays MK2 and MK3 and the Energy Condenser MK2 follow ProjectE's code. B194: a player may put a condenser's target in it,
  where ProjectE's refuses. B196: hoppers work from every side of a collector or a relay. B198: the pictures were
  made by this port's author, with the frames of their screens. B245, B246, B248: since 1.0.1 a relay uses up all that it
  burns, machines at the same place of two dimensions no longer share their EMC, and a machine at rest costs next to
  nothing. B246: on a dedicated server with regions turned on they still share it. B247: what a collector or a relay has
  made of less than one EMC is lost when the world closes. B199: so were the frames of the screens of the table, the
  chest, the bags and the furnaces, and the two rings of the table's circle.
- B208, B209, B210, B211, B213, B215, B217, B218, B220: the Dark Matter Pedestal and what fifteen items do on it follow
  ProjectE's code and are not played yet. B212: its sounds are vanilla's. B214: the game may refuse its arrows an
  owner. B216: an experience orb that is several in one counts whole in the Mind Stone, where ProjectE's counts one.
  B219: the watch on it hurries the same blocks as in the hand, over four ticks, and the mod's own machines one tick
  later. B221: the box that shows its reach with F3+B is left out. B222: its picture was made by this port's author.
- B25, B42, B223, B225, B227: the orb the Philosopher's Stone throws, repairing with covalence dust, the Tome of
  Knowledge and the lids of the chests follow ProjectE's code. B224: the tome is always
  crafted in survival, where ProjectE asks for a setting. B226: the creatures the orb gives can't be changed by a
  data pack. B228: a chest placed up or down before 0.31.0 opens to the north.
- B229: the Interdiction Torch follows ProjectE's code. B230: it pushes monsters and shots only,
  or every creature by a setting. B231: its flames come from the server.
- B232, B233, B234, B236, B238: the Gem Armour, and walking on water and lava with it or the amulets, follow ProjectE's
  code. B235: the leggings measure a fall by the way the player went. B237: its lightning and
  explosion are off until turned on in Options > Mods, and the player is told so. B239: its look is our own.
- B240, B241: `/transmuta emc` and `/transmuta knowledge` follow ProjectE's code; only `emc add` was asked to be played. B242: the values
  set with `/transmuta setemc` are in config/transmuta/custom_emc.json, in a simpler form than ProjectE's.
  B243: `/transmuta dumpmissingemc` runs on the server and lists every item without a value.
- B244: twelve of ProjectE's settings are on the mod's page of Options > Mods. They belong to the player, not to a world.
- B253: items newer than ProjectE's own values (cinnabar, sulfur, resin, pale moss, nautilus armor...) have values chosen
  for this port, close to those of the nearest older items.
- B254: items of other mods get values from their recipes, their machines' recipes, the common `c:` tags and a list of
  basic materials. When a recipe is unclear, or an item would give more EMC than it costs, the item has no value. A
  pack maker can add values with `data/<namespace>/custom_conversions/*.json`, a player with `/transmuta setemc`.
- B255, B256, B257, B258, B259, B260: the fuels, matters and stars of Project Expansion. B255: their
  blocks are as hard as this port's other blocks of fuel. B257: the stars are fireproof. B258: a collector gives out the
  fuel when the next one costs more EMC than it can hold, where the original keeps it forever. B259: a ring burns the
  costly fuels last, and the Philosopher's Stone's orb never. B260: their pictures are this port's own in other colours,
  not Project Expansion's.
- B261, B262, B263, B264, B265, B266, B267, B268: the collectors, relays and shard of Project Expansion.
  B261: these collectors replace ProjectE's Energy Collectors MK1 to MK3, which still work where they are placed and are
  worth as much EMC as the new ones; the first four hold more than the original's. B263: the relays replace ProjectE's
  Anti-Matter Relays MK1 to MK3 in the same way; they have no slots and burn no items. B262: they work by daylight alone, not by the light of lamps nor in the Nether, and give no comparator signal. B264: a
  relay's bonus is what its tooltip says, a twentieth of what the original's code adds. B268: their pictures are this
  port's own.
- B269, B270, B271, B272, B273, B274, B275, B276, B277, B278, B279, B280, B281, B282:
  the power flowers, EMC links, Compact Sun and Final Star of Project Expansion. B270: the
  flower's screen is this port's own, and a relay gives no bonus for a flower's EMC. B272: a link always refuses items
  that are enchanted, renamed, worn or full. B274: what a link sells by hand appears at the player's feet. B275: a flower or
  a link placed by nobody goes to the first player who clicks on it. B276: the sun's bonus is always 40. B279: each has
  one recipe. B281: the open table makes no sound for the EMC of the flowers. B282: the pictures are this port's own.
- B283, B284, B285, B286, B287, B288, B289, B290, B291, B292, B293, B294, B295, B296:
  the EMC storages, EMC pipes, ianthium, EMC refinery, Energy Condenser MK3 and transmutation interface of Project
  Expansion. B283: the last storage holds 9.2 quintillion EMC, not an endless amount. B285: the first storage
  also keeps the EMC of its star. B286: a pipe only takes EMC from the sides set to extract, nothing is pushed into it. B288,
  B292, B296: the screens and pictures are this port's own. B290: the refinery fills its store straight from what is beside
  it. B291: the condenser MK3 works as the MK2 does, larger and five times as fast, with one target and not one for each
  side. B292: its screen is the MK2's, wider. B293: the interface always refuses items that are enchanted, renamed, worn or full. B294: it was not tried with AE2 or
  Refined Storage.
- B297, B298, B299, B300, B301, B302, B303, B304: the endless items, the sharing book, the upgrader, the enchantment, the
  EMC on screen and the EMC lock of Project Expansion. B299 was not tried with two players. B297: the fuel goes out when its owner has no EMC
  or is away, until they carry it again. B299: one line says how much was learned, and a book that teaches nothing is kept.
  B300: a collector keeps its items when it is upgraded. B302: the EMC is shown in one of four corners. B303: a box with a
  locked item in it is refused too. B304: pictures and texts are this port's own.
- B305, B306, B307, B308, B309: the coloured chests, the books and the arcane table of Project Expansion. B305: a chest changes its colour with a bag and not with a dye, and holds no water. B306: the comparator
  follows within ten ticks. B307: the books have a screen of this port's own. B308: one button empties the grid; it has none
  to turn it or spread the items; the "+" of a recipe viewer such as JEI fills it. B309: pictures and texts are this port's own.
- Left out: B26 `/transmuta showbag` and ProjectE's other settings, B27 working with Curios and other mods beyond
  EMC values and JEI's "+" button in the arcane table.

## Building

```bash
cargo horizon-mod build --wasm
```

The mod is written to `target/horizon-mod/transmuta.hmod`.
