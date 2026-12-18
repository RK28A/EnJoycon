Un seul `EnJoycon.exe` qui annule le drift des sticks d'une manette Xbox : il reconnaît le stick lâché, apprend son repos réel et donne aux jeux une manette corrigée à la place de l'originale.

## Au programme

- Détection du stick lâché : retour à ressort, positions de repos apprises, immobilité, bruit mesuré en continu. Stick lâché, la sortie vaut exactement zéro.
- Bouton « Installer les pilotes » : EnJoycon télécharge les installateurs officiels de ViGEmBus et de HidHide, vérifie leur empreinte SHA-256, puis Windows demande votre accord.
- La manette d'origine est cachée aux jeux tant qu'EnJoycon est ouvert, et la manette corrigée prend la place du joueur 1.
- Boutons, gâchettes, croix et vibrations passent tels quels.
- Mode démo sans manette : bouton « Voir la démo » ou `EnJoycon.exe --demo`.

## Installer

1. Téléchargez `EnJoycon.exe` ci-dessous et lancez-le. L'exe n'est pas signé : si SmartScreen s'interpose, choisissez « Informations complémentaires », puis « Exécuter quand même ».
2. Cliquez sur « Installer les pilotes », acceptez les deux demandes de Windows, puis redémarrez Windows une fois.
3. Lancez EnJoycon avant vos jeux et avant Steam, et gardez-le ouvert.

## À savoir

- Windows 10 ou 11, en 64 bits. Deux manettes au maximum.
- Les jeux du Microsoft Store et du Game Pass peuvent encore lire la manette d'origine : HidHide ne masque pas les manettes Xbox partout.
- Première version, essayée avec une manette virtuelle sur une machine Windows 11 de test, pas encore avec une vraie manette : les retours sont bienvenus.
