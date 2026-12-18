//! Settings outside larp_game's table. Keep the menu values in the same
//! vocabulary as run::menu_choices. Only this allowlist can set child variables.
use super::Field;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Store {
    Menu,
    Options,
    Layer,
    Launcher,
    Env(&'static str),
}
use Store::*;

// Key, launcher page, destination, French label, choices (default first), hint.
type Extra = (
    &'static str,
    usize,
    Store,
    &'static str,
    &'static str,
    &'static str,
);

#[rustfmt::skip]
pub(super) const EXTRA: &[Extra] = &[
    ("display_monitor", 1, Options, "Moniteur", "default 1 2 3 4", "Numéro Windows. Placement automatique si absent"),
    ("display_mode", 1, Menu, "Mode d’affichage", "windowed borderless", "Le plein écran utilise une fenêtre sans bordure"),
    ("stretch", 1, Menu, "Étirer l’image", "0 1", "Remplir la fenêtre sans conserver les proportions"),
    ("no_tearing", 1, Env("LARP_NO_TEARING"), "Interdire le déchirement", "off on", "Retire le drapeau DXGI de déchirement. Peut affecter le VRR"),
    ("hdr", 1, Env("LARP_HDR"), "HDR10", "off on", "Nécessite le HDR actif dans Windows"),
    ("hdr_max_nits", 1, Env("LARP_HDR_MAX_NITS"), "Pic HDR (nits)", "default 400 600 800 1000 1400 2000 4000", "Par défaut, le moteur interroge le moniteur"),
    ("hdr_paper_white", 1, Env("LARP_HDR_PAPER_WHITE"), "Blanc de l’interface (nits)", "default 80 100 150 200 250 300 400 500", "En HDR10 uniquement"),
    ("upscaler_scale", 3, Env("LARP_UPSCALER_SCALE"), "Échelle manuelle (%)", "default 33 40 50 58 60 67 70 75 77 80 85 90 95 100", "Remplace le mode F10 et verrouille sa ligne pendant cette session"),
    ("dlss_preset", 3, Env("LARP_DLSS_PRESET"), "Preset DLSS demandé", "default A B C D E F G H I J K L M N O", "M par défaut. Le modèle utilisé dépend du fournisseur NGX et des modèles installés, notamment pour d4r"),
    ("fsr_version", 3, Env("LARP_FSR_VERSION"), "Version FSR souhaitée", "default 2.3 3.1 4.0 4.1", "Super-résolution uniquement. Si le pilote ne propose pas cette version, le fournisseur conserve son choix"),
    ("fsr_auto_exposure", 3, Env("LARP_FSR_AUTO_EXPOSURE"), "Exposition automatique FSR", "default off", "Expérimental. Conserver le choix du jeu ou le désactiver"),
    ("fsr_pre_exposure", 3, Env("LARP_FSR_PRE_EXPOSURE"), "Pré-exposition FSR", "default 0.25 0.5 1 2 4", "Expérimental. Modifie la pré-exposition à chaque appel FSR"),
    ("fsr_fg_version", 4, Options, "Version FSR FG souhaitée", "default 3.1 4.0", "Le pilote choisit la plus récente si la version demandée est absente"),
    ("fg_backend", 4, Menu, "Interface DLSS FG", "ngx streamline", "Streamline exige ses DLL et une chaîne de présentation dédiée"),
    ("fg_hudless", 4, Env("LARP_FG_HUDLESS"), "Exclure l’interface", "on off", "Utiliser la capture avant composition de l’interface"),
    ("fg_pace_made", 4, Env("LARP_FG_PACE_MADE"), "Cadencer après génération", "on off", "Démarrer le rythme à la première image générée"),
    ("reflex_sleep", 4, Env("LARP_REFLEX_SLEEP"), "Attente CPU Reflex", "on off", "Conserve les marqueurs Reflex même si l’attente est désactivée"),
    ("stream_budget", 5, Menu, "Budget de streaming (Mo)", "default 2000 3000 3500 4000 5000 6000", "Plafond du jeu de 3 977 Mo sur Series S et 6 236 Mo sur Series X"),
    ("card_budget", 5, Menu, "Limite de VRAM (Mo)", "default 4096 6144 8192 10240 12288 16384", "Plafond demandé au gestionnaire mémoire du jeu"),
    ("mip_precreate", 5, Env("LARP_MIPS_PRECREATE"), "Précréer les textures", "on off", "Radeon sous Windows natif, selon la mémoire disponible"),
    ("kept_mips_mb", 5, Env("LARP_KEPT_MIPS_MB"), "Textures inutilisées (Mio)", "default 0 128 256 384 512 768 1024", "Cache de textures. Zéro désactive la rétention"),
    ("dstorage_workers", 5, Env("LARP_DSTORAGE_WORKERS"), "Threads DirectStorage", "default 1 2 4 6 8 12 16", "Un nombre explicite ignore le plafond lié à la RAM"),
    ("dstorage_staging_mb", 5, Env("LARP_DSTORAGE_STAGING_MB"), "Tampon DirectStorage (Mio)", "default 16 32 64 128 256 512", "Mémoire de transit de décompression"),
    ("cores", 5, Env("LARP_CORES"), "Affinité CPU", "default fast ccd title free", "Cœurs rapides, premier CCD, placement console ou libre"),
    ("even_pacing", 5, Env("LARP_EVEN_PACING"), "Intervalles réguliers", "off on", "Expérimental. Évite de rattraper une image en retard"),
    ("preload_threads", 5, Env("LARP_PRELOAD_THREADS"), "Threads de compilation", "default 1 2 3 4 6 8", "Automatique tient compte du GPU et de la RAM. Une valeur forcée ignore le plafond mémoire"),
    ("pipeline_hold_priority", 5, Env("LARP_PIPELINE_HOLD_PRIORITY"), "Priorité de compilation", "below normal", "Pendant la préparation au menu"),
    ("pipeline_wait_ms", 5, Env("LARP_PIPELINE_WAIT_MS"), "Attente des pipelines (ms)", "default 0 2 4 8 12 16", "Budget par image pour les pipelines non permanents"),
    ("keep_graphics_pipelines", 5, Layer, "Garder tous les pipelines", "default off on", "Exige au moins 64 Go de RAM et une marge de mémoire engagée suffisante"),
    ("keep_drawn_pipelines", 5, Env("LARP_KEEP_DRAWN_PIPELINES"), "Conserver les pipelines utilisés", "on off", "Rétention en RAM limitée par la mémoire disponible"),
    ("keep_world_load", 5, Env("LARP_KEEP_WORLD_LOAD"), "Conserver au chargement du monde", "off on", "Jusqu’à 256 pipelines supplémentaires en RAM"),
    ("quad_prewarm", 5, Env("LARP_QUAD_PREWARM"), "Anticiper les variantes de fondu", "off on", "Accroît la consommation de RAM"),
    ("intro", 8, Launcher, "Vidéo d’introduction", "off on", "Désactivée, le lancement passe -skipToIIS"),
    ("controls", 8, Menu, "Commandes", "auto mnk pad", "Détection automatique, clavier et souris ou manette"),
    ("prompts", 8, Menu, "Symboles des touches", "auto xbox playstation keys", ""),
    ("ds_triggers", 8, Menu, "Gâchettes DualSense", "auto 1 0", ""),
    ("ds_trigger_strength", 8, Menu, "Intensité des gâchettes", "strong medium weak off", ""),
    ("ds_lightbar", 8, Menu, "Barre lumineuse DualSense", "dynamic off blue red amber magenta white", ""),
    ("ds_haptics", 8, Menu, "Haptique USB DualSense", "auto 1 0", ""),
    ("haptics_gain", 8, Menu, "Gain haptique (dB)", "8 0 4 6 10 12 14", ""),
    ("advisor", 8, Menu, "Conseils au démarrage", "1 0", ""),
    ("host_ram_floor_mb", 8, Env("LARP_HOST_RAM_FLOOR_MB"), "Réserve de RAM (Mio)", "default 512 768 1024 2048 4096 8192", "Seuil de création des copies côté GPU"),
    ("wait_spin_us", 8, Env("LARP_WAIT_SPIN_US"), "Attente active (µs)", "default 0 25 50 100 150 200", "Peut augmenter l’utilisation du CPU"),
    ("residency_priority", 8, Env("LARP_RESIDENCY_PRIORITY"), "Priorités mémoire WDDM", "on off", ""),
    ("opt_copy_batch", 8, Env("LARP_OPT_COPY_BATCH"), "Regrouper les copies GPU", "on off", ""),
    ("quad_variant_wait", 8, Env("LARP_QUAD_VARIANT_WAIT"), "Attendre la variante de fondu", "off on", "Peut provoquer des pauses à la première utilisation"),
    ("warm_manifest", 8, Env("LARP_WARM_MANIFEST"), "Manifeste des pipelines", "on verify off", "Vérifier retraduit les shaders pour comparer les noms des blobs"),
    ("pipeline_blobs_memory_mb", 8, Env("LARP_PIPELINE_BLOBS_MEMORY_MB"), "Cache PSO en RAM (Mio)", "default 0 256 512 1024 2048", "Seulement si le pilote ou l’adaptateur ne permet pas le cache disque"),
    ("perf_overlay", 9, Menu, "Panneau F9 au démarrage", "0 mini 1", ""),
    ("panel_corner", 9, Menu, "Position du panneau", "top-left top-right bottom-left bottom-right", ""),
    ("panel_scale", 9, Menu, "Taille du panneau (%)", "100 50 60 70 80 90 110 120 130 140 150", ""),
    ("panel_opacity", 9, Menu, "Opacité du panneau (%)", "50 0 25 75 100", ""),
    ("panel_color", 9, Menu, "Fond du panneau", "black plum graphite navy petrol forest wine violet brown midnight", ""),
    ("panel_small_detail", 9, Menu, "Détails du panneau compact", "1 0", ""),
    ("dred", 9, Env("LARP_D3D12_DRED"), "Diagnostic DRED", "off on", "Écrit un journal de diagnostic distinct en cas de perte du périphérique"),
    ("gpu_timings", 9, Launcher, "Mesures GPU détaillées", "on off", "Rapports des étapes, passes et éclairage dans gpu-timings.log"),
    ("name_objects", 9, Env("LARP_NAME_OBJECTS"), "Nommer les objets D3D12", "off on", ""),
    ("stacks_at_kill", 9, Env("LARP_STACKS_AT_KILL"), "Piles à l’arrêt du watchdog", "off on", ""),
    ("dlss_log", 9, Env("LARP_DLSS_LOG"), "Journal DLSS", "off on", ""),
];

pub(super) fn fields() -> impl Iterator<Item = Field> {
    EXTRA
        .iter()
        .map(|&(key, page, _, label, choices, about)| Field {
            key,
            page,
            label: label.to_owned(),
            about: about.to_owned(),
            choices: choices
                .split_ascii_whitespace()
                .map(str::to_owned)
                .collect(),
            experimental: matches!(
                key,
                "fsr_auto_exposure" | "fsr_pre_exposure" | "even_pacing"
            ),
        })
}
