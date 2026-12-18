# LARP AMZ pour Windows x64

## Premier démarrage

1. Extrayez le ZIP complet dans un dossier accessible en écriture. Gardez ensemble `LARP-AMZ.exe`, `bin`, `data` et les fichiers de configuration. Le paquet ne contient aucun fichier du jeu.
2. Ouvrez **LARP-AMZ.exe** sans élévation de privilèges. Cliquez sur **Choisir le dossier du jeu** et indiquez le dossier contenant `game_scarlett_master.exe`. Pour le changer, ouvrez **Diagnostics → Dossier du jeu**.
3. Sélectionnez **Series X** ou **Series S**. Le premier choix initialise la seconde console avec les mêmes réglages. Elles gardent ensuite des configurations indépendantes. Les deux utilisent le même `bin/larp.exe` et les sauvegardes de cette installation.
4. Réglez la sortie, le rendu et les limites dans les pages correspondantes. Survolez une ligne pour afficher son aide. Le filtre accepte le libellé et la clé interne. Les options « Essai » proviennent de réglages expérimentaux et peuvent ne produire aucun effet visible sur certaines versions du jeu.
5. **Jouer** démarre directement le jeu. **Préparer et jouer** traite d’abord les pipelines connus. Le démarrage automatique demande une fin confirmée, sans entrée manquante. Les symboles de validation dans le jeu restent ceux du jeu, selon les commandes et la manette.

**Avertissement pour la découverte à froid.** Un PC de test a redémarré de façon imprévue pendant un essai d’amorçage sans catalogue. La cause reste indéterminée. La découverte expérimentale exige une confirmation distincte. Pour éviter cette étape, annulez et revenez à **Jouer**. Un lancement ordinaire peut lui aussi compiler des pipelines.

## Commandes

- Utilisez la souris ou Tab et Maj+Tab pour parcourir les commandes. Les flèches déplacent le focus. Entrée active une commande. Page précédente et Page suivante changent de section. Échap revient à l’accueil.
- Une manette reconnue par Windows.Gaming.Input utilise la croix directionnelle, A et B, LB et RB. Le launcher lit aussi les boutons standard de certaines DualShock 4 et DualSense HID, avec Croix, Rond, L1 et R1. Les champs texte et le sélecteur Windows peuvent nécessiter le clavier ou la souris. Les contrôles physiques restent à valider.
- La fermeture du launcher laisse le jeu en cours. **Profils** propose aussi la fermeture automatique. Pendant une préparation, fermer demande l’arrêt et attend la fin des écritures. L’installateur optionnel d4r doit terminer son travail.

## Configurations et fichiers

**Profils** propose Performance, Équilibré, Qualité et Qualité maximale. Ces préréglages conservent la résolution de sortie, demandent FSR, coupent le flou et la génération d’images et choisissent respectivement Performance, Équilibré, Qualité et Natif. Performance réduit en plus les textures d’un niveau. La suggestion est une heuristique de VRAM dédiée, à vérifier sur votre matériel.

Les changements sont sauvegardés dans `launcher/profiles.ini`. **Appliquer à F10**, la préparation ou le lancement mettent à jour les fichiers du moteur. F10 reste utilisable pendant la partie, sauf pour les valeurs verrouillées explicitement par la commande ou l’environnement. Gardez le launcher ouvert pour mémoriser la configuration de la dernière session terminée avec un code de sortie nul. Une sortie normale ne certifie pas la qualité du rendu.

Donnez un nom au profil puis choisissez **Enregistrer**. Chargez-le, modifiez les réglages et sélectionnez **Mettre à jour** pour remplacer ce profil. **Exporter** écrit un fichier `launcher/profil-*.ini` contenant uniquement les réglages. **Importer** contrôle les clés et valeurs avant de modifier la configuration courante. **Réinitialiser** rétablit les réglages de référence. Les sauvegardes du jeu restent dans `data`.

La [matrice des réglages et limites](launcher-settings.md) détaille les fichiers, technologies et restrictions. Les versions FSR et presets DLSS sont des préférences. Vérifiez le fournisseur effectivement retenu dans le journal. Le modèle d4r est préparé séparément du DLSS FG. **Diagnostics → Préparer d4r** appelle à la demande l’installateur PowerShell de la distribution, sans console visible. Il vérifie le SHA-256 du téléchargement. L’archive ne distribue pas les modèles privés ou caches locaux.

## Shaders et pipelines

La [description technique](precompile.md) explique le catalogue, les clés, la reprise et le protocole. **Vérifier** relit les blobs référencés et contrôle leur intégrité. **Précompiler** réutilise le manifeste et les fichiers présents. **Reconstruire** régénère les PSO connus, sans suppression globale. Après une annulation, **Reprendre** réutilise les écritures terminées. Une préparation à total inconnu n’affiche aucun pourcentage. Le catalogue s’enrichit avec le jeu, notamment après le menu.

## Diagnostic et secours

**Diagnostics** affiche les moniteurs, les versions disponibles, la mémoire et le pilote. La marge DXGI est le budget du processus moins son usage lors de la sonde. Le rapport `launcher/diagnostic.txt` est local. Consultez `logs/precompile.log`, `logs/discovery.log`, `logs/d4r-install.log` et `logs/play.log`. DRED reste désactivé par défaut. Les sessions DRED utilisent `diagnostics` et celles sans précréation de textures utilisent `logs-no-precreate`. Relisez tout journal avant de le partager.

Les scripts `series-x.cmd`, `series-s.cmd`, `configure.cmd` et `benchmark.cmd` restent utilisables. Ne lancez pas plusieurs jeux, préparations ou benchmarks sur le même dossier. Le benchmark garde son protocole et ses propres réglages dans [benchmark.md](../benchmark.md).

## Compilation et distribution

Rust x64 MSVC suit `rust-toolchain.toml`. Lancez les commandes depuis la racine des sources. Le script crée un nouveau dossier et refuse une destination existante. Sans `-RuntimeZip`, il crée uniquement les fichiers de mise à jour. Pour un ZIP complet, fournissez le ZIP original Windows x64 v0.0.8, dont le script vérifie l’empreinte.

```powershell
cargo test --locked -p larp-launcher
cargo test --locked --workspace
cargo check --locked --workspace --features diagnostics
cargo build --locked --release -p larp
cargo build --locked --release -p larp-launcher
.\packaging\windows-radeon\build-update.ps1 -PackageDir .\target\LARP-AMZ -RuntimeZip .\Larp-AMZ-v0.0.8-Windows-x64.zip
```

Le launcher emploie egui/eframe, le rendu natif Glow et les API Windows. Le décor vectoriel est dessiné en Rust. Direction d’interface inspirée de [unslop de Damir Sokolovsky](https://github.com/heydamir/unslop), [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
