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

C’est un mod WebAssembly : le même fichier `transmuta.hmod` marche sur macOS, Windows et Linux.

## Ce que fait le mod

- **EMC** : les objets montrent leur valeur dans leur infobulle. Les valeurs viennent de fichiers de données et des
  recettes du jeu.
- **Table et tablette de transmutation** : brûle un objet pour l’apprendre et gagner son EMC, puis refais-le quand tu
  veux. Ton EMC et ce que tu as appris sont sauvegardés avec toi, même si tu meurs.
- **Pierre philosophale** : change les blocs du monde, ouvre un établi n’importe où et fabrique les combustibles
  alchimiques.
- **Machines** : collecteurs d’énergie et relais d’antimatière MK1 à MK3, condenseurs d’énergie MK1 et MK2, coffre
  alchimique, fours de matière noire et rouge, piédestal de matière noire.
- **Équipement** : outils en matière noire et rouge qui creusent plus large en se chargeant, armures en matière noire,
  en matière rouge et de gemme.
- **Objets magiques** : anneaux, amulettes, pierres, étoiles de Klein, seize sacs alchimiques, gemme de densité
  éternelle, montre du temps qui s’écoule, talisman de réparation, œil mercuriel, baguettes de sourcier, novas et torche
  d’interdiction.
- **Commandes** pour les opérateurs, avec `/transmuta`, et douze réglages dans Options > Mods.

Touches de départ : V pour charger, B pour changer de mode, R pour lancer un projectile, C pour la fonction spéciale.
Elles se changent dans Options > Contrôles.

**Sur un serveur**, le mod doit aussi être installé sur le serveur : sans cela, il ne fait rien.

## Différences avec l’original

Le portage suit le code de ProjectE, qui a été lu pour cela. Le guide de portage d’Horizon demande de ne pas le lire :
ce portage s’en écarte donc sur ce point. Il a été écrit avec l’aide d’une IA, Claude.

Les principales différences :

- l’interface de la table est nouvelle : un creuset, huit objets épinglés, une recherche, des tris et un filtre ;
- les images sont celles de ce mod, et les sons sont ceux du jeu ;
- l’éclair et l’explosion de l’armure de gemme sont éteints au départ, et s’allument dans Options > Mods ;
- le tome de connaissance peut toujours se fabriquer en survie ;
- la commande `showbag`, certains réglages et les liens avec JEI ou Curios ne sont pas là ;
- les objets des autres mods reçoivent une valeur EMC tout seuls quand leurs recettes sont claires ; sinon ils n’en ont
  pas, et on peut leur en donner une avec `/transmuta setemc`.

La liste complète est [en anglais](README.md#differences-from-the-original), et les preuves de chaque point sont dans
[PORT.md](PORT.md).

## Construire le mod

```bash
cargo horizon-mod build --wasm
```

Le fichier est créé dans `target/horizon-mod/transmuta.hmod`.
