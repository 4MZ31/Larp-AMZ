# Benchmark automatique du prologue

Double-clique sur **`benchmark.cmd`**. Le jeu démarre sur une sauvegarde vierge,
franchit les écrans de départ et rejoue le prologue. **Au bateau, prends la
manette et récupère les trois colis largués par l'avion.** Tu gardes la main
pendant les **3 min 04,880 s** restantes de la prise. Le minuteur continue
pendant une pause. À l'échéance, le jeu se ferme automatiquement.
Laisse la console ouverte pour voir le bilan après la fermeture du jeu.

La mesure s'arrête avant la première accélération du bateau. Tes commandes
manuelles ne sont ni enregistrées dans la prise ni comptées dans le score.
Le lanceur indique quand reprendre la main. Aucun bouton de validation n'est
nécessaire. Prévois une manette branchée pour cette partie.

Compare uniquement les rapports de version 3 avec `scope` égal à
`prologue_before_boat`, `comparable` égal à `true` et les mêmes réglages.
Les anciens scores qui incluaient la navigation couvrent une autre durée.

## Avant de lancer

- Utiliser le dossier de jeu configuré dans `game-dir.txt` et Python 3.9 ou plus récent
  accessible par la commande `python`. Fermer les autres sessions du jeu.
- Lancer `benchmark.cmd -Check` pour contrôler les fichiers et charger le profil
  sans exécuter le jeu. Une version incompatible du titre, un trajet absent ou une
  empreinte différente arrêtent le lanceur. Il ne propose aucun enregistrement.
- Par défaut, le prologue utilise Series X, 2 560 × 1 440, FSR natif, génération
  d'images désactivée et une limite de 60 images/s. Le profil de benchmark est
  indépendant des réglages personnels. Le budget de streaming et le moniteur
  suivent `options.ini`. Les variantes `-SeriesS` et `-NoMipPrecreate` conservent
  les mêmes commandes. Comparer les résultats à réglages identiques.
- Le premier lancement peut être long pendant la compilation des shaders.
  Les trois secondes qui suivent le préchargement précèdent la confirmation
  automatique du menu. Les mouvements avant le premier cycle n'ont pas été enregistrés.
  Le lanceur estime qu'un menu attend une action quand deux relevés de rendu successifs
  se stabilisent. Pour le premier écran, les deux relevés doivent se situer entre
  37 et 39 appels de rendu par image (38 observés sur les mentions légales).
  Le lanceur demande alors deux impulsions
  du stick gauche vers le bas pour atteindre « Suivant », puis A. Sur les écrans suivants
  encore bloqués, il tente une ligne vers le bas puis A, jusqu'à 16 séquences au total.
  La détection repose sur le nombre d'appels de rendu par image et peut varier selon
  l'écran. Les lignes `benchmark: menu` de `play.log.err` indiquent les commandes envoyées.
  Le premier cycle interrompt toute navigation et commence au premier état de la prise.
  Si le jeu reste dans les menus, le lanceur arrête l'essai sans attribuer de score.

## Ce que contient chaque essai

À la reprise en main, le lanceur fige les mesures du prologue. Il attend la
fermeture du jeu pour écrire le rapport et afficher le bilan dans la console.
Après un double-clic, appuie sur une touche pour fermer cette dernière.
Le rapport est conservé dans `benchmarks/runs/<date UTC>/result.json`.
Les sauvegardes de la partie manuelle restent dans
cette session. Le prochain benchmark recommence sur un profil vierge.
Le dossier de données ne reçoit initialement que le fichier de réglages fourni.
Les sauvegardes et le stockage du jeu normal ne sont jamais repris. Une nouvelle
exécution après interruption utilise un autre dossier. Le cache de benchmark
`benchmarks/cache/` est conservé entre passages sur la même installation.
Distinguer le premier passage des suivants dans les comparaisons.

| Fichier de la session | Rôle |
|---|---|
| `result.json` | Identité du build, paramètres, contrôle des états et mesures. |
| `replay.bin` et `inputs.bin` | Référence complète et états publiés pendant le prologue automatique. |
| `timeline.bin` | Intervalles de la prise, en microsecondes. |
| `source.csv` | Indice de la prise utilisé à chaque cycle réel, dans l'ordre de `frames.csv`. |
| `frames.csv` | Cycle depuis zéro, temps monotone en microsecondes et numéro d'image de rendu observé. |
| `play.log.err`, `gpu-timings.log` | Journaux du moteur et fenêtres de présentation. |
| `check.log` | Contrôle hors jeu uniquement, sans score. |
| `rejected.json` | Cause d'un arrêt avant la production du rapport. |

Le lanceur compare chaque état publié aux 28 octets de son indice source.
Un rejeu incomplet, une transition perdue, un repère manquant ou une dérive
excessive invalident le résultat. Le rapport donne les FPS rendus, la durée
couverte, le plus long intervalle et les nombres d'intervalles d'au moins
50, 100 et 500 ms. Ces seuils sont inclusifs. Le calcul divise le nombre
d'intervalles de présentation par leur durée cumulée sur les fenêtres complètes
et valides entre `benchmark: started` et `benchmark: handoff`. Une fenêtre
qui chevauche la reprise manuelle est exclue. En dessous de 90 % de couverture, `rendered_fps` vaut
`null` et la commande signale une mesure indisponible.

Les « 1 % low », « 0,1 % low » et « 0,01 % low » sont calculés sur l'ensemble
des images retenues. Pour chaque seuil, le lanceur prend la fraction la plus
lente, arrondie au nombre d'images supérieur, puis divise ce nombre par la
durée cumulée de ces images en secondes. La console indique la taille de chaque
échantillon. Quelques images peuvent donc suffire à faire varier le 0,01 % low.
Une série incomplète rend ces trois valeurs indisponibles.

La console affiche aussi les moyennes et les pics observés pendant le prologue.
Le CPU correspond au temps processeur du jeu rapporté à la capacité des
processeurs logiques disponibles. La RAM est la mémoire résidente du processus.
Les relevés du moteur donnent l'activité GPU et la VRAM locale utilisée.
Ces relevés périodiques peuvent manquer de courts pics. Les compteurs absents
sont signalés comme indisponibles. Les journaux du moteur continuent pendant
la navigation, qui reste exclue de tous les calculs.

## Synchronisation

La référence fournie dans `bin/prologue.csv` encode uniquement les changements
de boutons, gâchettes et axes. Le lanceur rétablit chaque état maintenu et toutes
les périodes neutres jusqu'au cycle 36 841. Le SHA-256 du flux LARPPAD1 est
`989c69996b7ebdd6c759edab8dcb8e4f7f61e7739bc12d3881345100d8df846d`.
Le moteur en vérifie aussi le BLAKE3 avant de démarrer.

Le fichier `bin/prologue-us.csv` contient les intervalles réels de la prise,
lus de gauche à droite et de haut en bas. Le lanceur et le moteur contrôlent
leur empreinte. Après le chargement initial, le moteur choisit à chaque cycle
l'état d'origine correspondant au temps monotone écoulé. Il peut répéter
une valeur ou passer des échantillons analogiques intermédiaires. Il préserve
les changements de boutons, les activations et les retours au repos des
gâchettes et de chaque stick. Il ne ralentit pas le rendu.

Avant chaque plage de commandes, la manette reste neutre jusqu'au repère attendu.
Le lanceur surveille uniquement la session vierge en cours. Les lignes `benchmark: anchor`
du journal confirment les recalages. En l'absence de repère, le lanceur finit
par interrompre l'essai sans score.

| Début dans la prise | Repère pendant la période neutre précédente |
|---|---|
| 12 587 | Quatrième écriture du profil du joueur. |
| 20 315 | Transition avant la visée, estimée sur douze relevés de rendu successifs. |
| 31 305, reprise manuelle | Deuxième écriture de la sauvegarde de mission. |

Le moteur contrôle les 36 842 états de la prise, puis rejoue uniquement les
indices 0 à 31 304 inclus. Le dernier état est neutre. Le cycle 31 305
correspond à la première accélération en bateau, vers 17 min 37 s dans la
prise hors menus. Le troisième repère ajuste cette estimation. Le moteur
rend alors la main sans envoyer cette accélération. Le nombre de cycles
réels varie selon les FPS. La fermeture est programmée par le moteur à partir
de cette reprise, même si le calcul du score échoue. Le rapport indique
`automatic_shutdown` pour distinguer la fin prévue d'une fermeture anticipée.

Le rapport contrôle les deux plages actives et le dernier LT (10,516 s dans la prise).
La tolérance est de 150 ms sur les durées et le 99e centile des écarts,
et de 500 ms sur le pire écart dans chaque plage. Un écart de plus de 10 %
sur la durée neutre avant la visée ou avant le bateau invalide le score, même
si le recalage a permis de poursuivre. Ces seuils sont empiriques. Les repères
visuels peuvent varier selon les réglages. Un essai accepté peut encore
différer par la position exacte, la physique ou le trafic.

## Intégration dans les builds Windows

La compilation de `larp` prépare les fichiers du benchmark dans le dossier
`windows-radeon` à côté du binaire Cargo. Depuis la racine du dépôt,
`./packaging/windows-radeon/build-update.ps1 -PackageDir <nouveau-dossier>`
assemble le binaire et les fichiers du benchmark en une mise à jour à appliquer
sur le runtime Radeon complet correspondant. Les bibliothèques et shaders du
runtime restent nécessaires. Ne jamais distribuer les dossiers de sessions,
les sauvegardes ni les journaux d'un utilisateur.

Voir aussi `docs/setup-and-quickstart.md`, `docs/environment-variables.md`,
`docs/controls-and-input.md` et `tools/frame-report/README.md`.
