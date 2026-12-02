use std::sync::atomic::{AtomicUsize, Ordering};

pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("es", "Español"),
    ("pt", "Português"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("ja", "日本語"),
    ("zh", "简体中文"),
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);

pub fn set_language(code: &str) {
    CURRENT.store(index_of(code).unwrap_or(0), Ordering::Relaxed);
}

pub fn index_of(code: &str) -> Option<usize> {
    let base = code.split(['-', '_']).next().unwrap_or(code).to_ascii_lowercase();
    LANGUAGES.iter().position(|(c, _)| *c == base)
}

pub fn resolve(setting: &str, preferred: &[String]) -> &'static str {
    if setting != "auto" {
        if let Some(i) = index_of(setting) {
            return LANGUAGES[i].0;
        }
    }
    preferred.iter().find_map(|p| index_of(p)).map(|i| LANGUAGES[i].0).unwrap_or("en")
}

#[derive(Debug, Clone, Copy)]
pub enum T {
    About,
    Hide,
    HideOthers,
    ShowAll,
    Quit,
    Settings,
    CheckForUpdates,
    File,
    Open,
    OpenUrl,
    Close,
    Playback,
    PlayPause,
    JumpBack,
    JumpForward,
    TakeScreenshot,
    Window,
    Minimize,
    FloatOnTop,
    EnterFullScreen,
    Plugins,
    OpenPluginsFolder,
    NoPlugins,
    Disabled,
    Mute,
    Subtitles,
    Audio,
    PlaybackSpeed,
    Back10,
    Forward10,
    Off,
    Normal,
    NoAudioTracks,
    External,
    Track,
    TextSize,
    Smaller,
    Larger,
    SubtitleDelay,
    ResetDelay,
    LoadSubtitle,
    OpenUrlMessage,
    Cancel,
    DropHint,
    PlaybackFailed,
    General,
    Language,
    Automatic,
    Quality,
    QualityEfficient,
    QualityBalanced,
    QualityHigh,
    Hdr,
    ClickToPause,
    AutoUpdate,
    CheckNow,
    SubtitleLanguages,
    AudioLanguages,
    LanguagesHint,
    Font,
    Size,
    Color,
    Outline,
    BackgroundBox,
    Bold,
    Position,
    OverrideAss,
    RestartToApply,
    UpdateAvailable,
    UpdateNow,
    Downloading,
    RestartToUpdate,
    UpToDate,
    UpdateFailed,
}

pub fn tr(key: T) -> &'static str {
    table(key)[CURRENT.load(Ordering::Relaxed)]
}

pub fn trf(key: T, arg: &str) -> String {
    tr(key).replace("{}", arg)
}

fn table(key: T) -> [&'static str; 7] {
    use T::*;
    match key {
        About => [
            "About Vega",
            "Acerca de Vega",
            "Sobre o Vega",
            "À propos de Vega",
            "Über Vega",
            "Vega について",
            "关于 Vega",
        ],
        Hide => [
            "Hide Vega",
            "Ocultar Vega",
            "Ocultar Vega",
            "Masquer Vega",
            "Vega ausblenden",
            "Vega を非表示",
            "隐藏 Vega",
        ],
        HideOthers => [
            "Hide Others",
            "Ocultar otros",
            "Ocultar outros",
            "Masquer les autres",
            "Andere ausblenden",
            "ほかを非表示",
            "隐藏其他",
        ],
        ShowAll => {
            ["Show All", "Mostrar todo", "Mostrar tudo", "Tout afficher", "Alle einblenden", "すべてを表示", "全部显示"]
        }
        Quit => {
            ["Quit Vega", "Salir de Vega", "Encerrar Vega", "Quitter Vega", "Vega beenden", "Vega を終了", "退出 Vega"]
        }
        Settings => ["Settings…", "Ajustes…", "Ajustes…", "Réglages…", "Einstellungen …", "設定…", "设置…"],
        CheckForUpdates => [
            "Check for Updates…",
            "Buscar actualizaciones…",
            "Verificar atualizações…",
            "Rechercher des mises à jour…",
            "Nach Updates suchen …",
            "アップデートを確認…",
            "检查更新…",
        ],
        File => ["File", "Archivo", "Arquivo", "Fichier", "Ablage", "ファイル", "文件"],
        Open => ["Open…", "Abrir…", "Abrir…", "Ouvrir…", "Öffnen …", "開く…", "打开…"],
        OpenUrl => {
            ["Open URL…", "Abrir URL…", "Abrir URL…", "Ouvrir une URL…", "URL öffnen …", "URL を開く…", "打开 URL…"]
        }
        Close => ["Close", "Cerrar", "Fechar", "Fermer", "Schließen", "閉じる", "关闭"],
        Playback => ["Playback", "Reproducción", "Reprodução", "Lecture", "Wiedergabe", "再生", "播放"],
        PlayPause => [
            "Play / Pause",
            "Reproducir / Pausa",
            "Reproduzir / Pausar",
            "Lecture / Pause",
            "Wiedergabe / Pause",
            "再生 / 一時停止",
            "播放 / 暂停",
        ],
        JumpBack => [
            "Back 10 Seconds",
            "Retroceder 10 s",
            "Voltar 10 s",
            "Reculer de 10 s",
            "10 s zurück",
            "10 秒戻る",
            "后退 10 秒",
        ],
        JumpForward => [
            "Forward 10 Seconds",
            "Avanzar 10 s",
            "Avançar 10 s",
            "Avancer de 10 s",
            "10 s vor",
            "10 秒進む",
            "前进 10 秒",
        ],
        TakeScreenshot => [
            "Take Screenshot",
            "Capturar pantalla",
            "Capturar tela",
            "Capture d’écran",
            "Bildschirmfoto",
            "スクリーンショット",
            "截图",
        ],
        Window => ["Window", "Ventana", "Janela", "Fenêtre", "Fenster", "ウインドウ", "窗口"],
        Minimize => ["Minimize", "Minimizar", "Minimizar", "Réduire", "Im Dock ablegen", "しまう", "最小化"],
        FloatOnTop => [
            "Float on Top",
            "Mantener encima",
            "Manter na frente",
            "Garder au premier plan",
            "Im Vordergrund",
            "最前面に表示",
            "置顶",
        ],
        EnterFullScreen => [
            "Enter Full Screen",
            "Pantalla completa",
            "Tela cheia",
            "Plein écran",
            "Vollbildmodus",
            "フルスクリーンにする",
            "进入全屏",
        ],
        Plugins => ["Plugins", "Plugins", "Plugins", "Plugins", "Plug-ins", "プラグイン", "插件"],
        OpenPluginsFolder => [
            "Open Plugins Folder",
            "Abrir carpeta de plugins",
            "Abrir pasta de plugins",
            "Ouvrir le dossier des plugins",
            "Plug-in-Ordner öffnen",
            "プラグインフォルダを開く",
            "打开插件文件夹",
        ],
        NoPlugins => [
            "No plugins installed",
            "No hay plugins instalados",
            "Nenhum plugin instalado",
            "Aucun plugin installé",
            "Keine Plug-ins installiert",
            "プラグインはありません",
            "未安装插件",
        ],
        Disabled => {
            ["(disabled)", "(desactivado)", "(desativado)", "(désactivé)", "(deaktiviert)", "(無効)", "（已停用）"]
        }
        Mute => ["Mute", "Silenciar", "Silenciar", "Couper le son", "Ton aus", "消音", "静音"],
        Subtitles => ["Subtitles", "Subtítulos", "Legendas", "Sous-titres", "Untertitel", "字幕", "字幕"],
        Audio => ["Audio", "Audio", "Áudio", "Audio", "Audio", "オーディオ", "音频"],
        PlaybackSpeed => [
            "Playback Speed",
            "Velocidad",
            "Velocidade",
            "Vitesse de lecture",
            "Geschwindigkeit",
            "再生速度",
            "播放速度",
        ],
        Back10 => [
            "Back 10 Seconds",
            "Retroceder 10 s",
            "Voltar 10 s",
            "Reculer de 10 s",
            "10 s zurück",
            "10 秒戻る",
            "后退 10 秒",
        ],
        Forward10 => [
            "Forward 10 Seconds",
            "Avanzar 10 s",
            "Avançar 10 s",
            "Avancer de 10 s",
            "10 s vor",
            "10 秒進む",
            "前进 10 秒",
        ],
        Off => ["Off", "Desactivados", "Desativadas", "Désactivés", "Aus", "オフ", "关闭"],
        Normal => ["Normal", "Normal", "Normal", "Normale", "Normal", "標準", "正常"],
        NoAudioTracks => [
            "No audio tracks",
            "Sin pistas de audio",
            "Sem faixas de áudio",
            "Aucune piste audio",
            "Keine Tonspuren",
            "オーディオトラックなし",
            "无音轨",
        ],
        External => ["external", "externo", "externo", "externe", "extern", "外部", "外部"],
        Track => ["Track {}", "Pista {}", "Faixa {}", "Piste {}", "Spur {}", "トラック {}", "轨道 {}"],
        TextSize => [
            "Text Size",
            "Tamaño del texto",
            "Tamanho do texto",
            "Taille du texte",
            "Textgröße",
            "文字サイズ",
            "文字大小",
        ],
        Smaller => ["Smaller", "Más pequeño", "Menor", "Plus petit", "Kleiner", "小さく", "缩小"],
        Larger => ["Larger", "Más grande", "Maior", "Plus grand", "Größer", "大きく", "放大"],
        SubtitleDelay => {
            ["Delay: {}", "Retraso: {}", "Atraso: {}", "Décalage : {}", "Verzögerung: {}", "遅延: {}", "延迟：{}"]
        }
        ResetDelay => [
            "Reset Delay",
            "Restablecer retraso",
            "Redefinir atraso",
            "Réinitialiser le décalage",
            "Verzögerung zurücksetzen",
            "遅延をリセット",
            "重置延迟",
        ],
        LoadSubtitle => [
            "Add Subtitle File…",
            "Añadir archivo de subtítulos…",
            "Adicionar arquivo de legenda…",
            "Ajouter un fichier de sous-titres…",
            "Untertiteldatei hinzufügen …",
            "字幕ファイルを追加…",
            "添加字幕文件…",
        ],
        OpenUrlMessage => [
            "Paste a video or stream URL.",
            "Pega la URL de un video o stream.",
            "Cole a URL de um vídeo ou stream.",
            "Collez l’URL d’une vidéo ou d’un flux.",
            "Füge die URL eines Videos oder Streams ein.",
            "動画またはストリームの URL を貼り付けてください。",
            "粘贴视频或直播流的 URL。",
        ],
        Cancel => ["Cancel", "Cancelar", "Cancelar", "Annuler", "Abbrechen", "キャンセル", "取消"],
        DropHint => [
            "Drop a video here, or press ⌘O",
            "Suelta un video aquí o pulsa ⌘O",
            "Solte um vídeo aqui ou pressione ⌘O",
            "Déposez une vidéo ici ou appuyez sur ⌘O",
            "Video hier ablegen oder ⌘O drücken",
            "動画をここにドロップするか ⌘O を押してください",
            "将视频拖到这里，或按 ⌘O",
        ],
        PlaybackFailed => [
            "Couldn’t play this item",
            "No se pudo reproducir",
            "Não foi possível reproduzir",
            "Lecture impossible",
            "Wiedergabe nicht möglich",
            "再生できませんでした",
            "无法播放此项目",
        ],
        General => ["General", "General", "Geral", "Général", "Allgemein", "一般", "通用"],
        Language => ["Language", "Idioma", "Idioma", "Langue", "Sprache", "言語", "语言"],
        Automatic => ["Automatic", "Automático", "Automático", "Automatique", "Automatisch", "自動", "自动"],
        Quality => [
            "Video quality",
            "Calidad de video",
            "Qualidade do vídeo",
            "Qualité vidéo",
            "Videoqualität",
            "画質",
            "视频质量",
        ],
        QualityEfficient => [
            "Efficient (lowest energy)",
            "Eficiente (menor consumo)",
            "Eficiente (menor consumo)",
            "Économe (énergie minimale)",
            "Effizient (geringster Verbrauch)",
            "省電力",
            "节能（最低能耗）",
        ],
        QualityBalanced => ["Balanced", "Equilibrada", "Equilibrada", "Équilibrée", "Ausgewogen", "バランス", "均衡"],
        QualityHigh => ["High", "Alta", "Alta", "Élevée", "Hoch", "高画質", "高"],
        Hdr => [
            "Use HDR when available",
            "Usar HDR cuando esté disponible",
            "Usar HDR quando disponível",
            "Utiliser le HDR si disponible",
            "HDR verwenden, wenn verfügbar",
            "利用可能な場合は HDR を使用",
            "可用时使用 HDR",
        ],
        ClickToPause => [
            "Click video to play or pause",
            "Clic en el video para reproducir o pausar",
            "Clique no vídeo para reproduzir ou pausar",
            "Cliquer sur la vidéo pour lire ou mettre en pause",
            "Klick auf das Video startet oder pausiert",
            "動画をクリックで再生 / 一時停止",
            "点击视频播放或暂停",
        ],
        AutoUpdate => [
            "Check for updates automatically",
            "Buscar actualizaciones automáticamente",
            "Verificar atualizações automaticamente",
            "Rechercher les mises à jour automatiquement",
            "Automatisch nach Updates suchen",
            "アップデートを自動的に確認",
            "自动检查更新",
        ],
        CheckNow => {
            ["Check Now", "Buscar ahora", "Verificar agora", "Vérifier", "Jetzt suchen", "今すぐ確認", "立即检查"]
        }
        SubtitleLanguages => [
            "Preferred subtitle languages",
            "Idiomas de subtítulos preferidos",
            "Idiomas de legenda preferidos",
            "Langues de sous-titres préférées",
            "Bevorzugte Untertitelsprachen",
            "優先する字幕の言語",
            "首选字幕语言",
        ],
        AudioLanguages => [
            "Preferred audio languages",
            "Idiomas de audio preferidos",
            "Idiomas de áudio preferidos",
            "Langues audio préférées",
            "Bevorzugte Audiosprachen",
            "優先するオーディオの言語",
            "首选音频语言",
        ],
        LanguagesHint => [
            "Comma separated, e.g. en,es,ja",
            "Separados por comas, p. ej. es,en,ja",
            "Separados por vírgula, ex.: pt,en,ja",
            "Séparées par des virgules, ex. fr,en,ja",
            "Durch Kommas getrennt, z. B. de,en,ja",
            "カンマ区切り（例: ja,en）",
            "以逗号分隔，例如 zh,en,ja",
        ],
        Font => ["Font", "Fuente", "Fonte", "Police", "Schrift", "フォント", "字体"],
        Size => ["Size", "Tamaño", "Tamanho", "Taille", "Größe", "サイズ", "大小"],
        Color => ["Color", "Color", "Cor", "Couleur", "Farbe", "色", "颜色"],
        Outline => ["Outline", "Contorno", "Contorno", "Contour", "Kontur", "縁取り", "描边"],
        BackgroundBox => [
            "Background box",
            "Fondo detrás del texto",
            "Fundo atrás do texto",
            "Fond derrière le texte",
            "Hintergrundbox",
            "背景ボックス",
            "背景框",
        ],
        Bold => ["Bold", "Negrita", "Negrito", "Gras", "Fett", "太字", "粗体"],
        Position => [
            "Vertical position",
            "Posición vertical",
            "Posição vertical",
            "Position verticale",
            "Vertikale Position",
            "縦位置",
            "垂直位置",
        ],
        OverrideAss => [
            "Apply style to styled (ASS) subtitles",
            "Aplicar estilo a subtítulos ASS",
            "Aplicar estilo a legendas ASS",
            "Appliquer le style aux sous-titres ASS",
            "Stil auf ASS-Untertitel anwenden",
            "ASS 字幕にもスタイルを適用",
            "将样式应用于 ASS 字幕",
        ],
        RestartToApply => [
            "Restart Vega to apply the new language.",
            "Reinicia Vega para aplicar el idioma.",
            "Reinicie o Vega para aplicar o idioma.",
            "Redémarrez Vega pour appliquer la langue.",
            "Starte Vega neu, um die Sprache zu übernehmen.",
            "言語を反映するには Vega を再起動してください。",
            "重新启动 Vega 以应用新语言。",
        ],
        UpdateAvailable => [
            "Vega {} is available",
            "Vega {} está disponible",
            "Vega {} está disponível",
            "Vega {} est disponible",
            "Vega {} ist verfügbar",
            "Vega {} が利用可能です",
            "Vega {} 已可用",
        ],
        UpdateNow => ["Update", "Actualizar", "Atualizar", "Mettre à jour", "Aktualisieren", "アップデート", "更新"],
        Downloading => [
            "Downloading update…",
            "Descargando actualización…",
            "Baixando atualização…",
            "Téléchargement de la mise à jour…",
            "Update wird geladen …",
            "アップデートをダウンロード中…",
            "正在下载更新…",
        ],
        RestartToUpdate => [
            "Restart to Update",
            "Reiniciar para actualizar",
            "Reiniciar para atualizar",
            "Redémarrer pour mettre à jour",
            "Neu starten zum Aktualisieren",
            "再起動してアップデート",
            "重新启动以更新",
        ],
        UpToDate => [
            "Vega is up to date",
            "Vega está actualizado",
            "O Vega está atualizado",
            "Vega est à jour",
            "Vega ist aktuell",
            "Vega は最新です",
            "Vega 已是最新版本",
        ],
        UpdateFailed => [
            "Update failed: {}",
            "Error al actualizar: {}",
            "Falha na atualização: {}",
            "Échec de la mise à jour : {}",
            "Update fehlgeschlagen: {}",
            "アップデートに失敗しました: {}",
            "更新失败：{}",
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_preferred_languages() {
        assert_eq!(resolve("auto", &["es-PE".into(), "en-US".into()]), "es");
        assert_eq!(resolve("auto", &["ko-KR".into(), "pt-BR".into()]), "pt");
        assert_eq!(resolve("auto", &["ko-KR".into()]), "en");
        assert_eq!(resolve("ja", &["es".into()]), "ja");
        assert_eq!(resolve("zh-Hans", &[]), "zh");
    }

    #[test]
    fn formats_arguments() {
        set_language("es");
        assert_eq!(trf(T::UpdateAvailable, "0.2.0"), "Vega 0.2.0 está disponible");
        set_language("en");
    }
}
