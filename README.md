# EnJoycon

Un seul `.exe` pour Windows qui annule le drift des sticks d'une manette Xbox. Il lit la manette, reconnaît le moment où vous lâchez un stick, apprend sa position de repos réelle, puis donne aux jeux une manette corrigée à la place de l'originale.

![Le panneau d'EnJoycon en mode démo](docs/panneau.png)

## Avant d'installer

Sur une manette Xbox Series ou Elite 2, essayez d'abord le recalibrage officiel des sticks, dans l'application Accessoires Xbox. Il corrige la manette elle-même, sans rien laisser tourner sur le PC. Microsoft prévient qu'il ne rattrape pas toujours un stick usé : EnJoycon est fait pour ce cas, et pour les manettes plus anciennes qui n'ont pas ce recalibrage.

## Installer

1. Branchez votre manette Xbox : USB, Bluetooth ou adaptateur sans fil.
2. Téléchargez `EnJoycon.exe` depuis la page [Releases](../../releases) et lancez-le. L'exe n'est pas signé : si SmartScreen s'interpose, choisissez « Informations complémentaires », puis « Exécuter quand même ».
3. Au premier lancement, cliquez sur « Installer les pilotes ». EnJoycon télécharge [ViGEmBus](https://github.com/nefarius/ViGEmBus) et [HidHide](https://github.com/nefarius/HidHide), Windows vous demande votre accord pour chacun, puis redémarrez Windows une fois.
4. Lancez EnJoycon avant vos jeux, et avant Steam. Gardez-le ouvert, même réduit. Quand le panneau annonce « Tout est prêt », les jeux ne voient plus que la manette corrigée.

Sans manette sous la main, le bouton « Voir la démo » (ou `EnJoycon.exe --demo`) simule une manette dont les deux sticks driftent : attrapez un stick à la souris, puis lâchez-le.

## Pourquoi deux pilotes

Windows ne laisse aucun programme modifier ce qu'une manette envoie aux jeux. Il faut donc en créer une seconde, corrigée, et cacher la première :

- ViGEmBus crée la manette corrigée, vue par les jeux comme une manette Xbox 360.
- HidHide cache la manette d'origine. Sans lui, les jeux voient les deux manettes et lisent en premier celle qui drifte.

EnJoycon cache l'originale tant qu'il est ouvert. Quand vous le fermez, ou quand Windows s'éteint, elle redevient visible.

- EnJoycon ne touche qu'aux manettes qu'il a masquées lui-même : vos réglages HidHide restent intacts.
- Après un arrêt brutal (plantage, fin de tâche), la manette reste masquée. Relancez EnJoycon puis fermez-le normalement.
- Si le panneau indique que HidHide ne répond pas, fermez sa fenêtre de configuration : HidHide n'accepte qu'un programme à la fois.
- Le mode inversé de HidHide n'est pas pris en charge : tant qu'il est actif, EnJoycon ne masque rien.

## Limites connues

- Windows 10 ou 11, en 64 bits.
- Deux manettes au maximum.
- Un jeu déjà ouvert garde la manette d'origine : fermez-le, puis relancez-le après EnJoycon.
- HidHide annonce lui-même que le masquage des manettes Xbox n'est pas fiable partout. Les jeux du Microsoft Store et du Game Pass peuvent encore lire l'originale. Le panneau le signale quand il le détecte ; débranchez alors la manette et rebranchez-la, EnJoycon ouvert.
- Les jeux affichent une manette Xbox 360 : mêmes boutons, mêmes sticks. Les vibrations des gâchettes et le bouton Partager ne sont pas transmis.
- Dans Steam, les zones mortes de Steam Input règlent aussi un petit drift, jeu par jeu, sans rien installer.

## Ce qu'EnJoycon installe

Rien sans votre accord. Les deux pilotes viennent des pages officielles de Nefarius (ViGEmBus 1.22.0, HidHide 1.5.230). EnJoycon télécharge l'installateur, vérifie son empreinte SHA-256, puis laisse Windows vous demander confirmation. Un fichier qui ne correspond pas n'est jamais lancé. Pour retirer un pilote : Paramètres de Windows, Applications.

## Comment le stick lâché est reconnu

Un simple seuil de zone morte ne sait pas distinguer un drift d'une petite inclinaison voulue. EnJoycon croise plusieurs indices :

- le retour à ressort : un stick lâché revient d'un coup et s'immobilise, un pouce ne fait pas ça ;
- les positions de repos apprises : chaque lâcher affine jusqu'à quatre points de repos par stick, conservés d'une session à l'autre ;
- l'immobilité de machine : aucun pouce ne tient un stick parfaitement fixe pendant plusieurs secondes ;
- le bruit propre au stick, mesuré en continu, qui règle seul les tolérances et le lissage.

Tant que le stick est jugé lâché, la sortie vaut exactement zéro et le point de repos suit les lentes dérives. Au branchement, un stick immobile est tenu pour lâché : son drift n'atteint pas les jeux, même avant le premier apprentissage. Dès que vous le touchez, la sortie repart sans latence ajoutée, recentrée sur le repos appris, avec toute la course disponible. Le rebond du stick au retour et les faux contacts sont filtrés. Un repos déduit de la seule immobilité reste provisoire : au premier mouvement, la sortie repart du dernier repos confirmé. Une erreur d'apprentissage s'efface d'elle-même au fil des lâchers suivants.

Boutons, gâchettes et croix passent tels quels. Les vibrations demandées par les jeux reviennent à la manette d'origine.

## Réglages

| Réglage | Effet |
| --- | --- |
| Sensibilité | Doux attend davantage avant de couper, Agressif coupe au plus vite. |
| Drift maximal | Au-delà de cette valeur, un stick immobile est pris pour un geste voulu. |
| Anti-rebond | Ignore le rebond du stick quand il revient au centre. |
| Lissage | Adoucit un stick bruité, sans toucher aux sticks sains. |
| Vibrations | Transmet à votre manette les vibrations demandées par les jeux. |
| Masquer l'originale | Cache la manette d'origine aux jeux pendant qu'EnJoycon est ouvert. Installe HidHide au besoin. |
| Recentrer | Réapprend tout de suite le repos d'un stick, sans y toucher pendant une demi-seconde. |

Les réglages et l'apprentissage sont enregistrés dans `%APPDATA%\EnJoycon\config.json`. EnJoycon ne modifie jamais la mémoire de la manette.

## État du projet

Première version. Le filtre est validé par simulation (parties aléatoires sur des sticks bruités, collants ou à faux contacts) et l'ensemble compte plus de quatre-vingts tests automatiques. Sur une machine Windows 11 de test, une manette virtuelle qui drifte a servi d'originale : la manette corrigée en ressort sans drift, boutons et vibrations compris. À chaque release, le workflow télécharge de nouveau les deux installateurs et contrôle leur empreinte.

Restent à essayer : une vraie manette Xbox, et le masquage d'une manette Xbox par HidHide, qu'aucune machine de test ne permet. Les retours sont bienvenus.

## Compiler

```bash
cargo test
```

```bash
cargo build --release
```

```bash
cargo run -- --demo
```

Pour publier une version : changez `version` dans `Cargo.toml`, mettez à jour `.github/notes.md`, puis poussez sur `main`. Le workflow `Release` compile `EnJoycon.exe` sous Windows, crée la release `v` suivie de la version et y attache l'exe. Une version déjà publiée n'est jamais refaite.

## Crédits

- Manette virtuelle : [ViGEmBus](https://github.com/nefarius/ViGEmBus), sous licence BSD-3-Clause.
- Masquage de la manette d'origine : [HidHide](https://github.com/nefarius/HidHide), sous licence MIT.
- Police : M PLUS Rounded 1c, sous licence SIL Open Font License (voir `assets/fonts/OFL.txt`).

EnJoycon ne redistribue pas ces pilotes : il télécharge leurs installateurs officiels. Xbox est une marque de Microsoft ; EnJoycon n'est pas affilié à Microsoft.
