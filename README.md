# EnJoycon

Un seul `.exe` pour Windows qui annule le drift des Joy-Con. Il lit les sticks, reconnaît le moment où vous les lâchez, apprend la position de repos réelle de chaque stick, puis envoie aux jeux une manette Xbox 360 virtuelle propre.

![Le panneau d'EnJoycon en mode démo](docs/panneau.png)

## Installer

1. Installez le pilote [ViGEmBus](https://github.com/nefarius/ViGEmBus/releases/latest). C'est lui qui crée la manette virtuelle.
2. Appairez vos Joy-Con dans le Bluetooth de Windows (bouton de synchro maintenu jusqu'au défilement des lumières). Une manette Pro fonctionne aussi, en Bluetooth ou en USB.
3. Téléchargez `EnJoycon.exe` depuis la page [Releases](../../releases) et lancez-le. Rien d'autre à installer.
4. Dans vos jeux, utilisez la manette « Xbox 360 » qui vient d'apparaître. Gardez EnJoycon ouvert, même réduit.

Sans manette sous la main, le bouton « Voir la démo » (ou `EnJoycon.exe --demo`) simule deux Joy-Con qui driftent : attrapez un stick à la souris, puis lâchez-le.

## Éviter les entrées en double

Le jeu voit à la fois le Joy-Con d'origine et la manette virtuelle. La plupart des jeux n'écoutent que la manette Xbox, mais pas tous :

- Steam : désactivez Steam Input pour les manettes Switch (Paramètres, Manette).
- Autres cas : masquez les Joy-Con avec [HidHide](https://github.com/nefarius/HidHide/releases/latest).

## Comment le stick lâché est reconnu

Un simple seuil de zone morte ne sait pas distinguer un drift d'une petite inclinaison voulue. EnJoycon croise plusieurs indices :

- le retour à ressort : un stick lâché revient d'un coup et s'immobilise, un pouce ne fait pas ça ;
- les positions de repos apprises : chaque lâcher affine jusqu'à quatre points de repos par stick, conservés d'une session à l'autre ;
- l'immobilité de machine : aucun pouce ne tient un stick parfaitement fixe pendant plusieurs secondes ;
- le bruit propre au stick, mesuré en continu, qui règle seul les tolérances et le lissage.

Tant que le stick est jugé lâché, la sortie vaut exactement zéro et le point de repos suit les lentes dérives. Dès que vous le touchez, la sortie repart sans latence ajoutée, recentrée sur le repos appris, avec toute la course disponible. Le rebond du stick au retour et les faux contacts sont filtrés. Un repos déduit de la seule immobilité reste provisoire : au premier mouvement, la sortie repart du dernier repos confirmé. Une erreur d'apprentissage s'efface d'elle-même au fil des lâchers suivants.

## Réglages

| Réglage | Effet |
| --- | --- |
| Sensibilité | Doux attend davantage avant de couper, Agressif coupe au plus vite. |
| Drift maximal | Au-delà de cette valeur, un stick immobile est pris pour un geste voulu. |
| Anti-rebond | Ignore le rebond du stick quand il revient au centre. |
| Lissage | Adoucit un stick bruité, sans toucher aux sticks sains. |
| Manette unique | Réunit Joy-Con gauche et droit en une seule manette. Sinon, chacun devient une manette tenue à l'horizontale. |
| Boutons Nintendo | A/B et X/Y gardent leur étiquette au lieu de leur position. |
| Recentrer | Réapprend tout de suite le repos d'un stick, sans y toucher pendant une demi-seconde. |

Les réglages et l'apprentissage sont enregistrés dans `%APPDATA%\EnJoycon\config.json`. EnJoycon ne modifie jamais la mémoire des manettes.

## État du projet

Première version. Le filtre est validé par simulation (35 tests automatiques, dont des parties aléatoires sur des sticks bruités, collants ou à faux contacts). Les essais sur de vraies manettes restent à faire : les retours sont bienvenus. Les Joy-Con de la Switch 2 ne sont pas pris en charge.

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

Pour publier une version : mettez à jour `version` dans `Cargo.toml`, puis poussez un tag du même nom (`v0.1.0`). Le workflow `Release` compile `EnJoycon.exe` sous Windows et l'attache à la release GitHub. Il peut aussi être lancé à la main depuis l'onglet Actions.

## Crédits

- Protocole des manettes : [Nintendo Switch Reverse Engineering](https://github.com/dekuNukem/Nintendo_Switch_Reverse_Engineering).
- Manette virtuelle : [ViGEmBus](https://github.com/nefarius/ViGEmBus).
- Police : M PLUS Rounded 1c, sous licence SIL Open Font License (voir `assets/fonts/OFL.txt`).

EnJoycon n'est pas affilié à Nintendo.
