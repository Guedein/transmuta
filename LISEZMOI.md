# Transmuta

<img src="icon.png" alt="Un creuset rempli d’or change la pierre en diamant" width="160">

[English](README.md) | **Français**

**De l’alchimie pour [Horizon](https://github.com/horizon-rust/horizon) (Minecraft Java 26.4.1).** Change tes objets en
EMC, puis l’EMC en objets que tu as appris.

Transmuta est un portage non officiel du code sous licence MIT de [ProjectE](https://github.com/sinkillerj/ProjectE)
(Copyright (c) 2020 Sin Tachikawa et l’équipe de ProjectE), lui-même une nouvelle version d’Equivalent Exchange 2, de
x3n0ph0b3. **L’équipe de ProjectE n’a pas fait ce mod, ne l’approuve pas et ne s’en occupe pas : signale les problèmes
ici, jamais chez elle.** La licence d’origine est gardée telle quelle dans [LICENSE](LICENSE), et [NOTICE](NOTICE) dit
ce qui vient de l’original. Les images ont été faites pour ce mod.

Depuis la 1.2.0, il a aussi les carburants, les matières, les étoiles, les collecteurs, les relais,
les fleurs d’énergie, les liens d’EMC, les tuyaux et les machines de [Project Expansion](https://github.com/DonovanDMC/ProjectExpansion) (licence MIT, Copyright (c) 2025 Donovan_DMC). Son
auteur n’a pas fait ce mod et ne s’en occupe pas non plus.

C’est un mod WebAssembly : le même fichier `transmuta.hmod` marche sur macOS, Windows et Linux.

## Ce que fait le mod

- **EMC** : les objets montrent leur valeur dans leur infobulle. Les valeurs viennent de fichiers de données et des
  recettes du jeu.
- **Table et tablette de transmutation** : brûle un objet pour l’apprendre et gagner son EMC, puis refais-le quand tu
  veux. Ton EMC et ce que tu as appris sont sauvegardés avec toi, même si tu meurs.
- **Pierre philosophale** : change les blocs du monde, ouvre un établi n’importe où et fabrique les combustibles
  alchimiques.
- **Machines** : collecteurs, relais, condenseurs d’énergie MK1 à MK3, coffre
  alchimique, fours de matière noire et rouge, piédestal de matière noire.
- **Équipement** : outils en matière noire et rouge qui creusent plus large en se chargeant, armures en matière noire,
  en matière rouge et de gemme.
- **Objets magiques** : anneaux, amulettes, pierres, étoiles de Klein, seize sacs alchimiques, gemme de densité
  éternelle, montre du temps qui s’écoule, talisman de réparation, œil mercuriel, baguettes de sourcier, novas et torche
  d’interdiction.
- **Pour la fin du jeu** : douze carburants et douze matières de plus, du magenta au changeant, et dix-huit étoiles plus
  grandes (Magnum, Colossale et Gargantuesque), dont la dernière garde 3,5 trillions d’EMC.
- **De l’EMC tout seul** : les fleurs d’énergie t’envoient de l’EMC tant que leur zone est chargée. Les liens d’EMC brûlent ce que les
  entonnoirs apportent, et te ressortent l’objet choisi. Un soleil compact multiplie une fleur ou un collecteur par 40.
- **Réseaux d’EMC** : cinq stockages, des tuyaux avec cinq améliorations, et une clé pour régler leurs côtés. L’ianthium,
  un nouveau minerai, et la raffinerie qui en fait des lingots. Le condenseur d’énergie MK3, un MK2 plus grand et plus rapide, et une
  interface pour les réseaux d’autres mods.
- **Petits plus** : un carburant et un steak infinis payés en EMC, un livre pour partager son savoir, l’améliorateur qui fait
  passer une machine posée au niveau suivant, l’enchantement Alchemical Collection, l’EMC affichée à l’écran et un verrou
  (Alt + clic) contre les erreurs.
- **Voyages et rangement** : quatre livres alchimiques t’emmènent aux lieux que tu as gardés, contre de l’EMC. Seize coffres de
  couleur ouvrent tes sacs alchimiques, pour toi et pour tes entonnoirs. La table et la tablette arcaniques ont un établi à côté de la table.
- **Commandes** pour les opérateurs, avec `/transmuta`, et quatorze réglages dans Options > Mods.

Touches de départ : V pour charger, B pour changer de mode, R pour lancer un projectile, C pour la fonction spéciale.
Elles se changent dans Options > Contrôles.

**Sur un serveur**, le mod doit aussi être installé sur le serveur : sans cela, il ne fait rien.

## Un bug, un problème, une idée ?

**[Dis-le-moi ici](https://github.com/Guedein/transmuta/issues/new/choose)**, en français ou en anglais. Sans retenue : aucun signalement n’est trop petit, et il n’a pas
besoin d’être parfait. Raconte ce que tu as fait et ce qui s’est passé, avec une image ou une vidéo si tu peux. Les avis,
bons ou mauvais, sont aussi les bienvenus.

Il faut un compte GitHub gratuit. Le bouton Issues de Transmuta, dans la liste des mods du jeu, mène au même endroit.

## Différences avec l’original

Le portage suit le code de ProjectE, qui a été lu pour cela. Le guide de portage d’Horizon demande de ne pas le lire :
ce portage s’en écarte donc sur ce point. Il a été écrit avec l’aide d’une IA, Claude.

Les principales différences :

- l’interface de la table est nouvelle : un creuset, huit objets épinglés, une recherche, des tris et un filtre ;
- les images sont celles de ce mod, et les sons sont ceux du jeu ;
- l’éclair et l’explosion de l’armure de gemme sont éteints au départ, et s’allument dans Options > Mods ;
- le tome de connaissance peut toujours se fabriquer en survie ;
- la commande `showbag`, certains réglages et les liens avec Curios ne sont pas là ; avec JEI, seul le bouton « + » de la table
  arcanique marche ;
- les collecteurs de Project Expansion remplacent les collecteurs d’énergie MK1 à MK3 : ceux qui sont déjà posés marchent
  toujours et valent autant d’EMC que les nouveaux ;
- ils marchent à la lumière du jour seulement, pas à celle des lampes ni dans le Nether,
  et le bonus de ses relais est celui que dit leur infobulle, vingt fois moins que dans son code ;
- un collecteur rend le carburant quand le suivant coûte plus d’EMC qu’il ne peut en garder, au lieu de rester bloqué ;
- un lien d’EMC refuse toujours les objets enchantés, renommés, usés ou remplis, pour ne rien te faire perdre ;
- le soleil compact multiplie toujours par 40 ;
- le condenseur MK3 marche comme le MK2, avec un seul objet à choisir : 70 cases de chaque côté, et jusqu’à cinq piles
  transformées à la fois ;
- le stockage infini garde 9,2 milliards de milliards d’EMC, et un tuyau ne prend l’EMC que des côtés réglés pour aspirer ;
- le livre de partage n’a pas encore été essayé à deux joueurs ;
- l’interface de transmutation n’a pas encore été essayée avec AE2 ni Refined Storage ;
- les anneaux brûlent les carburants les plus chers en dernier ;
- les objets des autres mods reçoivent une valeur EMC tout seuls quand leurs recettes sont claires ; sinon ils n’en ont
  pas, et on peut leur en donner une avec `/transmuta setemc`.

La liste complète est [en anglais](README.md#differences-from-the-original), et les preuves de chaque point sont dans
[PORT.md](PORT.md).

## Construire le mod

```bash
cargo horizon-mod build --wasm
```

Le fichier est créé dans `target/horizon-mod/transmuta.hmod`.
