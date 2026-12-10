# LARP DLSS 4.5 AMD

**[Télécharger le ZIP Windows x64](https://github.com/4MZ31/LARP-DLSS4.5-AMD/releases/download/v1.2.4-amd-dlss45-beta.2/Larp-DLSS45-AMD-Windows-x64-beta2.zip)** · [Notes de la bêta 2](https://github.com/4MZ31/LARP-DLSS4.5-AMD/releases/tag/v1.2.4-amd-dlss45-beta.2)

Build expérimental Windows x64 pour essayer DLSS 4.5 Super Resolution via d4r sur Radeon. Sur RX 7800 XT, avec le pilote Windows 32.0.32029.2010, d4r a initialisé le moteur Direct3D 12 natif et enregistré au moins 600 images avec le modèle M, de 1920 × 1088 vers 3840 × 2160. La compatibilité des autres GPU reste à vérifier.

## Premier lancement

1. Extraire tout le ZIP dans un nouveau dossier accessible en écriture.
2. Exécuter `preparer-d4r.cmd` une fois. L’outil télécharge d4r windows.11.30, vérifie son SHA-256 et ouvre l’installateur amont. Accepter le téléchargement des dépendances et la préparation des modèles pour la carte locale. Prévoir une connexion Internet, plusieurs Go libres et quelques minutes. Le premier téléchargement peut dépasser 1 Go.
3. Exécuter `configure.cmd` et sélectionner son propre dossier de jeu contenant `game_scarlett_master.exe`.
4. Lancer `series-s.cmd` ou `series-x.cmd`. Les deux profils utilisent le même exécutable. Le réglage initial est DLSS en mode Performance avec la génération d’images désactivée.

Pour vérifier le résultat sur votre carte, ouvrir `logs/play.log` et `bin/d4r-native/d4r_nvngx.log` après avoir affiché le jeu. Chercher `SuperSampling.Available=1`, puis une ligne `engine frame … recorded on D3D12` contenant `preset M`. Pour un retour, préciser la carte, le pilote et le profil Series S ou X.

## Sources et compilation

Ce dépôt contient les sources du build basé sur LARP AMD `54ec3f6`. Les fichiers des lanceurs se trouvent dans `packaging/windows-radeon`. Pour compiler sous Windows depuis la racine, utiliser `cargo build --locked --release -p larp` avec la chaîne Rust indiquée dans `rust-toolchain.toml`. [Projet LARP d’origine](https://github.com/larpcity/larp) · [Documentation amont](README-upstream.md) · [Licence](LICENSE)
