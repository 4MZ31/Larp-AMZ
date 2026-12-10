# LARP DLSS 4.5 AMD

Build expérimental Windows x64 de LARP pour essayer DLSS 4.5 Super Resolution sur une Radeon compatible avec d4r. Les lanceurs Series S et Series X sont inclus.

**[Télécharger le build Windows x64 avec les deux lanceurs](https://github.com/4MZ31/LARP-DLSS4.5-AMD/releases/download/v1.2.4-amd-dlss45-beta.1/Larp-DLSS45-AMD-Windows-x64.zip)** · [Notes de version](https://github.com/4MZ31/LARP-DLSS4.5-AMD/releases/tag/v1.2.4-amd-dlss45-beta.1)

## Premier lancement

1. Extraire toute l’archive dans un dossier accessible en écriture et lancer `configure.cmd` pour sélectionner son propre dossier de jeu.
2. Préparer le paquet Windows x64 de d4r v0.1.5a selon sa notice. Copier son sous-dossier `d4r` préparé à côté de `bin/larp.exe`. Le sélecteur attendu est `bin/d4r/_nvngx.dll`. [Version d4r de référence](https://github.com/countervolts/d4r/releases/tag/v0.1.5a)
3. Choisir `Model = M` dans la section `[DLSS]` de `bin/d4r/d4r.ini`. Lancer `series-s.cmd` ou `series-x.cmd`, choisir **DLSS**, **Performance** et la génération d’images désactivée dans le menu Image (F10), puis redémarrer avec le même lanceur.

Le jeu et les modèles sont à fournir sur le PC de test. La compilation release est terminée. La compatibilité et le rendu sur le GPU du testeur restent à confirmer. Pour un retour, indiquer le modèle de Radeon, le pilote, le profil Series S/X, la résolution et si une image s’affiche en jeu.

## Sources et compilation

Ce dépôt contient les sources du build basé sur LARP AMD `54ec3f6`. Les fichiers des lanceurs se trouvent dans `packaging/windows-radeon`. Pour compiler sous Windows depuis la racine, utiliser `cargo build --locked --release -p larp` avec la chaîne Rust indiquée dans `rust-toolchain.toml`. [Projet LARP d’origine](https://github.com/larpcity/larp) · [Documentation amont](README-upstream.md) · [Licence](LICENSE)
