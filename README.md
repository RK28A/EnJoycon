# EnJoycon

Un seul `.exe` pour Windows qui annule le drift des Joy-Con. Il lit les sticks, reconnaît le moment où vous les lâchez, apprend la position de repos réelle de chaque stick, puis envoie aux jeux une manette Xbox 360 virtuelle propre.

![Le panneau d'EnJoycon en mode démo](docs/panneau.png)

## Installer

1. Appairez vos Joy-Con dans le Bluetooth de Windows (bouton de synchro maintenu jusqu'au défilement des lumières). Une manette Pro fonctionne aussi, en Bluetooth ou en USB.
2. Téléchargez `EnJoycon.exe` depuis la page [Releases](../../releases) et lancez-le. L'exe n'est pas signé : si SmartScreen s'interpose, choisissez « Informations complémentaires », puis « Exécuter quand même ».
3. Au premier lancement, cliquez sur « Installer le pilote ». EnJoycon télécharge [ViGEmBus](https://github.com/nefarius/ViGEmBus), le pilote qui crée la manette virtuelle, puis Windows vous demande votre accord.
4. Dans vos jeux, utilisez la manette « Xbox 360 » qui vient d'apparaître. Gardez EnJoycon ouvert, même réduit.

Sans manette sous la main, le bouton « Voir la démo » (ou `EnJoycon.exe --demo`) simule deux Joy-Con qui driftent : attrapez un stick à la souris, puis lâchez-le.

## Éviter les entrées en double

Le jeu voit à la fois le Joy-Con d'origine et la manette virtuelle. La plupart des jeux n'écoutent que la manette Xbox, mais pas tous.

Activez « Masquer les Joy-Con » : EnJoycon installe [HidHide](https://github.com/nefarius/HidHide) si besoin (il faut alors redémarrer Windows, une seule fois), puis cache les Joy-Con d'origine aux jeux tant qu'il est ouvert. Quand vous le fermez, ou quand Windows s'éteint, ils redeviennent visibles.

- EnJoycon ne touche qu'aux manettes qu'il a masquées lui-même : vos réglages HidHide restent intacts.
- Après un arrêt brutal (plantage, fin de tâche), les Joy-Con restent masqués. Relancez EnJoycon puis fermez-le normalement, ou désactivez l'option.
- Si l'option indique que HidHide ne répond pas, fermez sa fenêtre de configuration : HidHide n'accepte qu'un programme à la fois.
- Le mode inversé de HidHide n'est pas pris en charge : tant qu'il est actif, EnJoycon ne masque rien.
- Sans HidHide, dans Steam : désactivez Steam Input pour les manettes Switch (Paramètres, Manette).

## Ce qu'EnJoycon installe

Rien sans votre accord. Les deux pilotes viennent des pages officielles de Nefarius (ViGEmBus 1.22.0, HidHide 1.5.230). EnJoycon télécharge l'installateur, vérifie son empreinte SHA-256, puis laisse Windows vous demander confirmation. Un fichier qui ne correspond pas n'est jamais lancé. Pour retirer un pilote : Paramètres de Windows, Applications.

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
| Masquer les Joy-Con | Cache les Joy-Con d'origine aux jeux pendant qu'EnJoycon est ouvert. Installe HidHide au besoin. |
| Recentrer | Réapprend tout de suite le repos d'un stick, sans y toucher pendant une demi-seconde. |

Les réglages et l'apprentissage sont enregistrés dans `%APPDATA%\EnJoycon\config.json`. EnJoycon ne modifie jamais la mémoire des manettes.

## État du projet

Première version. Le filtre est validé par simulation (parties aléatoires sur des sticks bruités, collants ou à faux contacts) et l'ensemble compte plus de soixante-dix tests automatiques. L'installation des pilotes, la manette virtuelle (relue par XInput) et le masquage HidHide ont été essayés sur des machines Windows de test. À chaque release, le workflow télécharge de nouveau les deux installateurs et contrôle leur empreinte. Les essais avec de vraies manettes restent à faire : les retours sont bienvenus. Les Joy-Con de la Switch 2 ne sont pas pris en charge.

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

Pour publier une version : mettez à jour `version` dans `Cargo.toml`, puis créez une release GitHub dont le tag porte le même nom (`v0.1.0`). Le workflow `Release` compile `EnJoycon.exe` sous Windows et l'attache à la release. Pousser le tag seul fonctionne aussi. Une fois le workflow sur la branche par défaut, il se lance également à la main depuis l'onglet Actions, avec une option pour essayer l'installation réelle des pilotes.

## Crédits

- Protocole des manettes : [Nintendo Switch Reverse Engineering](https://github.com/dekuNukem/Nintendo_Switch_Reverse_Engineering).
- Manette virtuelle : [ViGEmBus](https://github.com/nefarius/ViGEmBus), sous licence BSD-3-Clause.
- Masquage des Joy-Con : [HidHide](https://github.com/nefarius/HidHide), sous licence MIT.
- Police : M PLUS Rounded 1c, sous licence SIL Open Font License (voir `assets/fonts/OFL.txt`).

EnJoycon ne redistribue pas ces pilotes : il télécharge leurs installateurs officiels. Il n'est pas affilié à Nintendo.
