#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmojiEntry {
    pub glyph: &'static str,
    pub name: &'static str,
    pub keywords: &'static [&'static str],
    pub category: &'static str,
}

pub const EMOJI_CATALOG: &[EmojiEntry] = &[
    // Popular / Reactions
    EmojiEntry {
        glyph: "🔥",
        name: "Fire",
        keywords: &["fire", "fuego", "hot", "caliente", "lit", "flame", "llama"],
        category: "Popular",
    },
    EmojiEntry {
        glyph: "🚀",
        name: "Rocket",
        keywords: &["rocket", "cohete", "launch", "lanzar", "ship", "fast", "rapido"],
        category: "Popular",
    },
    EmojiEntry {
        glyph: "✨",
        name: "Sparkles",
        keywords: &["sparkles", "brillo", "destellos", "magic", "magia", "clean", "new"],
        category: "Popular",
    },
    EmojiEntry {
        glyph: "✅",
        name: "Check Mark",
        keywords: &["check", "done", "ok", "yes", "listo", "hecho", "aprobado", "si"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "❤️",
        name: "Red Heart",
        keywords: &["heart", "love", "corazon", "amor", "quiero", "like"],
        category: "Hearts",
    },
    EmojiEntry {
        glyph: "👍",
        name: "Thumbs Up",
        keywords: &["thumbs", "up", "like", "ok", "pulgar", "bien", "genial", "aprobar"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "🎉",
        name: "Party Popper",
        keywords: &["party", "celebrate", "fiesta", "celebrar", "tada", "confetti"],
        category: "Popular",
    },
    EmojiEntry {
        glyph: "😀",
        name: "Grinning Face",
        keywords: &["smile", "happy", "grin", "sonrisa", "feliz", "alegre", "cara"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😃",
        name: "Smiling Face",
        keywords: &["smile", "joy", "happy", "sonreir", "contento"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😄",
        name: "Beaming Face",
        keywords: &["happy", "laugh", "smile", "risa", "feliz"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😁",
        name: "Grinning Eyes",
        keywords: &["grin", "teeth", "happy", "sonrisa", "dientes"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😅",
        name: "Sweat Smile",
        keywords: &["sweat", "nervous", "relief", "sudor", "nervioso", "alivio"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😂",
        name: "Tears of Joy",
        keywords: &["lol", "laugh", "cry", "funny", "risa", "llorar", "gracioso", "jajaja"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🤣",
        name: "Rolling Laughing",
        keywords: &["rofl", "laugh", "funny", "carcajada", "risa"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😊",
        name: "Blushing Smile",
        keywords: &["blush", "warm", "kind", "sonrojo", "amable", "dulce"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😉",
        name: "Winking Face",
        keywords: &["wink", "guino", "complice", "playful"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😍",
        name: "Heart Eyes",
        keywords: &["love", "adore", "enamorado", "encanta", "ojos"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🥰",
        name: "Smiling with Hearts",
        keywords: &["love", "affection", "carino", "amor", "tierno"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😎",
        name: "Sunglasses",
        keywords: &["cool", "sunglasses", "genial", "gafas", "lentes", "estilo"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🤩",
        name: "Star Struck",
        keywords: &["star", "amazed", "wow", "estrella", "asombrado", "increible"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🥳",
        name: "Partying Face",
        keywords: &["party", "birthday", "fiesta", "cumpleanos", "celebracion"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🤔",
        name: "Thinking Face",
        keywords: &["think", "hmm", "wonder", "pensar", "duda", "pensando"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🤨",
        name: "Raised Eyebrow",
        keywords: &["skeptic", "doubt", "ceja", "sospecha", "duda"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😐",
        name: "Neutral Face",
        keywords: &["neutral", "meh", "serio", "indiferente"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🙄",
        name: "Rolling Eyes",
        keywords: &["eyeroll", "annoyed", "ojos", "fastidio", "obvio"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😮",
        name: "Surprised Face",
        keywords: &["wow", "surprise", "shock", "sorpresa", "asombro"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🤯",
        name: "Exploding Head",
        keywords: &["mindblown", "wow", "explosion", "cabeza", "alucinante"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😴",
        name: "Sleeping Face",
        keywords: &["sleep", "tired", "zzz", "dormir", "sueno", "cansado"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😢",
        name: "Crying Face",
        keywords: &["sad", "cry", "tear", "triste", "llorar", "lagrima"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😭",
        name: "Loudly Crying",
        keywords: &["sob", "cry", "sad", "llanto", "tristeza"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😤",
        name: "Steaming Face",
        keywords: &["triumph", "huff", "frustrated", "enojado", "frustrado"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😡",
        name: "Angry Face",
        keywords: &["angry", "mad", "rage", "enfadado", "enojado", "rabia"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😱",
        name: "Screaming in Fear",
        keywords: &["scared", "fear", "panic", "miedo", "susto", "panico"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "😬",
        name: "Grimacing Face",
        keywords: &["awkward", "grimace", "incomodo", "ups"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🫠",
        name: "Melting Face",
        keywords: &["melt", "heat", "derretir", "calor", "pena"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🫡",
        name: "Saluting Face",
        keywords: &["salute", "respect", "yes sir", "saludo", "respeto", "entendido"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🤓",
        name: "Nerd Face",
        keywords: &["nerd", "geek", "glasses", "smart", "gafas", "estudiar"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "👻",
        name: "Ghost",
        keywords: &["ghost", "boo", "halloween", "fantasma"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "🤖",
        name: "Robot",
        keywords: &["robot", "bot", "ai", "ia", "machine", "maquina"],
        category: "Faces",
    },
    EmojiEntry {
        glyph: "💀",
        name: "Skull",
        keywords: &["skull", "dead", "calavera", "muerto"],
        category: "Faces",
    },
    // Gestures & Hands
    EmojiEntry {
        glyph: "👎",
        name: "Thumbs Down",
        keywords: &["thumbs", "down", "dislike", "no", "mal", "pulgar"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "👏",
        name: "Clapping Hands",
        keywords: &["clap", "bravo", "applause", "aplausos", "aplaudir"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "🙌",
        name: "Raising Hands",
        keywords: &["hooray", "praise", "celebrate", "manos", "arriba", "viva"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "🙏",
        name: "Folded Hands",
        keywords: &["please", "thanks", "pray", "gracias", "por favor", "rezar"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "🤝",
        name: "Handshake",
        keywords: &["deal", "agree", "handshake", "trato", "acuerdo", "saludo"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "👋",
        name: "Waving Hand",
        keywords: &["hello", "hi", "bye", "wave", "hola", "adios", "saludar"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "👌",
        name: "OK Hand",
        keywords: &["ok", "perfect", "perfecto", "vale", "listo"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "✌️",
        name: "Victory Hand",
        keywords: &["peace", "victory", "paz", "victoria"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "🤞",
        name: "Crossed Fingers",
        keywords: &["luck", "hope", "suerte", "ojala", "dedos"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "💪",
        name: "Flexed Biceps",
        keywords: &["strong", "power", "gym", "fuerza", "fuerte", "animo"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "👀",
        name: "Eyes",
        keywords: &["eyes", "look", "watch", "see", "ojos", "mirar", "ver"],
        category: "Gestures",
    },
    EmojiEntry {
        glyph: "🧠",
        name: "Brain",
        keywords: &["brain", "smart", "idea", "think", "cerebro", "inteligente"],
        category: "Gestures",
    },
    // Hearts & Colors
    EmojiEntry {
        glyph: "🧡",
        name: "Orange Heart",
        keywords: &["orange", "heart", "corazon", "naranja"],
        category: "Hearts",
    },
    EmojiEntry {
        glyph: "💛",
        name: "Yellow Heart",
        keywords: &["yellow", "heart", "corazon", "amarillo"],
        category: "Hearts",
    },
    EmojiEntry {
        glyph: "💚",
        name: "Green Heart",
        keywords: &["green", "heart", "corazon", "verde"],
        category: "Hearts",
    },
    EmojiEntry {
        glyph: "💙",
        name: "Blue Heart",
        keywords: &["blue", "heart", "corazon", "azul"],
        category: "Hearts",
    },
    EmojiEntry {
        glyph: "💜",
        name: "Purple Heart",
        keywords: &["purple", "heart", "corazon", "morado", "violeta"],
        category: "Hearts",
    },
    EmojiEntry {
        glyph: "🖤",
        name: "Black Heart",
        keywords: &["black", "heart", "corazon", "negro", "dark"],
        category: "Hearts",
    },
    EmojiEntry {
        glyph: "🤍",
        name: "White Heart",
        keywords: &["white", "heart", "corazon", "blanco"],
        category: "Hearts",
    },
    EmojiEntry {
        glyph: "💯",
        name: "Hundred Points",
        keywords: &["100", "perfect", "score", "cien", "total", "exacto"],
        category: "Hearts",
    },
    // Work, Dev & Tech
    EmojiEntry {
        glyph: "💻",
        name: "Laptop",
        keywords: &["laptop", "computer", "code", "dev", "portatil", "ordenador", "pc"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "🖥️",
        name: "Desktop Computer",
        keywords: &["desktop", "monitor", "screen", "pantalla", "escritorio", "pc"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "⌨️",
        name: "Keyboard",
        keywords: &["keyboard", "type", "teclado", "escribir"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "🖱️",
        name: "Computer Mouse",
        keywords: &["mouse", "click", "raton"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "📱",
        name: "Mobile Phone",
        keywords: &["phone", "mobile", "smartphone", "movil", "telefono", "celular"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "⚙️",
        name: "Gear",
        keywords: &["settings", "gear", "config", "ajustes", "engranaje", "configuracion"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "🛠️",
        name: "Hammer and Wrench",
        keywords: &["tools", "build", "fix", "herramientas", "reparar", "construir"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "🔧",
        name: "Wrench",
        keywords: &["wrench", "fix", "tool", "llave", "arreglar"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "🐛",
        name: "Bug",
        keywords: &["bug", "error", "debug", "bicho", "fallo"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "🧪",
        name: "Test Tube",
        keywords: &["test", "lab", "experiment", "prueba", "experimento"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "📦",
        name: "Package",
        keywords: &["package", "box", "release", "paquete", "caja", "build"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "📁",
        name: "Folder",
        keywords: &["folder", "directory", "files", "carpeta", "directorio"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "📄",
        name: "Document",
        keywords: &["file", "doc", "page", "documento", "archivo", "hoja"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "📝",
        name: "Memo",
        keywords: &["note", "memo", "write", "todo", "nota", "apunte", "escribir"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "📋",
        name: "Clipboard",
        keywords: &["clipboard", "copy", "paste", "portapapeles", "lista"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "📌",
        name: "Pushpin",
        keywords: &["pin", "important", "fijar", "chincheta", "importante"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "📎",
        name: "Paperclip",
        keywords: &["attach", "clip", "adjuntar", "clip"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "🔗",
        name: "Link",
        keywords: &["link", "url", "chain", "enlace", "cadena"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "🔍",
        name: "Magnifying Glass",
        keywords: &["search", "find", "zoom", "buscar", "lupa", "encontrar"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "🔒",
        name: "Locked",
        keywords: &["lock", "secure", "private", "candado", "seguro", "bloquear"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "🔓",
        name: "Unlocked",
        keywords: &["unlock", "open", "desbloquear", "abierto"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "🔑",
        name: "Key",
        keywords: &["key", "password", "auth", "llave", "clave", "contrasena"],
        category: "Tech",
    },
    EmojiEntry {
        glyph: "💡",
        name: "Light Bulb",
        keywords: &["idea", "tip", "bulb", "bombilla", "consejo", "luz"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "📧",
        name: "E-Mail",
        keywords: &["email", "mail", "message", "correo", "mensaje"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "📅",
        name: "Calendar",
        keywords: &["calendar", "date", "schedule", "calendario", "fecha", "agenda"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "⏰",
        name: "Alarm Clock",
        keywords: &["alarm", "timer", "time", "clock", "alarma", "reloj", "tiempo"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "⏱️",
        name: "Stopwatch",
        keywords: &["stopwatch", "timer", "cronometro", "temporizador"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "⏳",
        name: "Hourglass",
        keywords: &["wait", "loading", "time", "esperar", "reloj", "arena"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "📊",
        name: "Bar Chart",
        keywords: &["chart", "stats", "data", "grafica", "datos", "estadisticas"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "📈",
        name: "Chart Increasing",
        keywords: &["growth", "up", "trend", "subir", "crecimiento", "progreso"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "🎯",
        name: "Bullseye",
        keywords: &["target", "goal", "focus", "objetivo", "meta", "enfoque", "diana"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "🏆",
        name: "Trophy",
        keywords: &["trophy", "win", "award", "trofeo", "premio", "ganar"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "🔖",
        name: "Bookmark",
        keywords: &["bookmark", "save", "marcador", "favorito", "guardar"],
        category: "Work",
    },
    EmojiEntry {
        glyph: "🎨",
        name: "Artist Palette",
        keywords: &["color", "design", "art", "paint", "paleta", "diseno", "arte"],
        category: "Tech",
    },
    // Media & Audio
    EmojiEntry {
        glyph: "🎵",
        name: "Musical Note",
        keywords: &["music", "song", "audio", "musica", "cancion", "nota"],
        category: "Media",
    },
    EmojiEntry {
        glyph: "🎶",
        name: "Musical Notes",
        keywords: &["music", "melody", "musica", "melodia"],
        category: "Media",
    },
    EmojiEntry {
        glyph: "🎧",
        name: "Headphones",
        keywords: &["headphones", "audio", "listen", "auriculares", "cascos", "escuchar"],
        category: "Media",
    },
    EmojiEntry {
        glyph: "🔊",
        name: "Speaker Loud",
        keywords: &["volume", "audio", "sound", "volumen", "sonido", "altavoz"],
        category: "Media",
    },
    EmojiEntry {
        glyph: "🔇",
        name: "Muted Speaker",
        keywords: &["mute", "silent", "silencio", "silenciar"],
        category: "Media",
    },
    EmojiEntry {
        glyph: "🎙️",
        name: "Microphone",
        keywords: &["mic", "podcast", "voice", "microfono", "voz"],
        category: "Media",
    },
    EmojiEntry {
        glyph: "📷",
        name: "Camera",
        keywords: &["camera", "photo", "camara", "foto"],
        category: "Media",
    },
    EmojiEntry {
        glyph: "🎬",
        name: "Clapper Board",
        keywords: &["video", "movie", "film", "cine", "pelicula"],
        category: "Media",
    },
    EmojiEntry {
        glyph: "🎮",
        name: "Video Game",
        keywords: &["game", "gaming", "controller", "juego", "jugar", "mando"],
        category: "Media",
    },
    // Nature, Weather & Sky
    EmojiEntry {
        glyph: "☀️",
        name: "Sun",
        keywords: &["sun", "sunny", "day", "sol", "soleado", "dia", "calor"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "🌤️",
        name: "Sun Behind Cloud",
        keywords: &["weather", "cloud", "sun", "clima", "nube", "sol"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "☁️",
        name: "Cloud",
        keywords: &["cloud", "weather", "nube", "nublado"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "🌧️",
        name: "Rain Cloud",
        keywords: &["rain", "weather", "lluvia", "llover"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "⛈️",
        name: "Thunderstorm",
        keywords: &["storm", "thunder", "tormenta", "rayo"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "❄️",
        name: "Snowflake",
        keywords: &["snow", "cold", "winter", "nieve", "frio", "invierno"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "⚡",
        name: "High Voltage",
        keywords: &["lightning", "fast", "power", "energy", "rayo", "energia", "rapido"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "🌙",
        name: "Crescent Moon",
        keywords: &["moon", "night", "dark", "luna", "noche", "oscuro"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "⭐",
        name: "Star",
        keywords: &["star", "favorite", "estrella", "favorito"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "🌈",
        name: "Rainbow",
        keywords: &["rainbow", "colors", "arcoiris", "colores"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "💧",
        name: "Droplet",
        keywords: &["water", "drop", "liquid", "agua", "gota", "liquido"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "🌊",
        name: "Water Wave",
        keywords: &["wave", "ocean", "sea", "ola", "mar", "oceano"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "🌱",
        name: "Seedling",
        keywords: &["plant", "grow", "nature", "planta", "crecer", "brote"],
        category: "Nature",
    },
    EmojiEntry {
        glyph: "🌍",
        name: "Globe",
        keywords: &["earth", "world", "web", "mundo", "tierra", "global"],
        category: "Nature",
    },
    // Food & Drink
    EmojiEntry {
        glyph: "☕",
        name: "Hot Beverage",
        keywords: &["coffee", "tea", "cafe", "te", "desayuno", "break"],
        category: "Food",
    },
    EmojiEntry {
        glyph: "🍕",
        name: "Pizza",
        keywords: &["pizza", "food", "comida", "cena"],
        category: "Food",
    },
    EmojiEntry {
        glyph: "🍔",
        name: "Hamburger",
        keywords: &["burger", "food", "hamburguesa", "comida"],
        category: "Food",
    },
    EmojiEntry {
        glyph: "🌮",
        name: "Taco",
        keywords: &["taco", "food", "comida"],
        category: "Food",
    },
    EmojiEntry {
        glyph: "🍣",
        name: "Sushi",
        keywords: &["sushi", "japanese", "food", "comida"],
        category: "Food",
    },
    EmojiEntry {
        glyph: "🍺",
        name: "Beer Mug",
        keywords: &["beer", "drink", "cerveza", "bebida"],
        category: "Food",
    },
    EmojiEntry {
        glyph: "🍷",
        name: "Wine Glass",
        keywords: &["wine", "drink", "vino", "copa"],
        category: "Food",
    },
    EmojiEntry {
        glyph: "🎂",
        name: "Birthday Cake",
        keywords: &["cake", "birthday", "tarta", "pastel", "cumpleanos"],
        category: "Food",
    },
    // Symbols, Arrows & Math
    EmojiEntry {
        glyph: "❌",
        name: "Cross Mark",
        keywords: &["no", "cancel", "error", "close", "wrong", "cerrar", "cancelar", "mal"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "⚠️",
        name: "Warning",
        keywords: &["warning", "alert", "caution", "aviso", "alerta", "cuidado", "peligro"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "ℹ️",
        name: "Information",
        keywords: &["info", "help", "informacion", "ayuda"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "❓",
        name: "Question Mark",
        keywords: &["question", "help", "pregunta", "duda"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "❗",
        name: "Exclamation Mark",
        keywords: &["important", "alert", "exclamacion", "importante"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "➕",
        name: "Plus",
        keywords: &["plus", "add", "mas", "anadir", "sumar"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "➖",
        name: "Minus",
        keywords: &["minus", "remove", "menos", "quitar", "restar"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "➡️",
        name: "Right Arrow",
        keywords: &["arrow", "right", "next", "flecha", "derecha", "siguiente"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "⬅️",
        name: "Left Arrow",
        keywords: &["arrow", "left", "back", "flecha", "izquierda", "atras"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "⬆️",
        name: "Up Arrow",
        keywords: &["arrow", "up", "flecha", "arriba"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "⬇️",
        name: "Down Arrow",
        keywords: &["arrow", "down", "flecha", "abajo"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "🔄",
        name: "Refresh Arrows",
        keywords: &["refresh", "reload", "sync", "actualizar", "recargar", "sincronizar"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "→",
        name: "Arrow Right Symbol",
        keywords: &["arrow", "right", "flecha", "derecha", "symbol"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "←",
        name: "Arrow Left Symbol",
        keywords: &["arrow", "left", "flecha", "izquierda", "symbol"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "✓",
        name: "Check Symbol",
        keywords: &["check", "tick", "ok", "visto", "simbolo"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "•",
        name: "Bullet Point",
        keywords: &["bullet", "dot", "punto", "lista"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "…",
        name: "Ellipsis",
        keywords: &["ellipsis", "dots", "puntos", "suspensivos"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "°",
        name: "Degree Sign",
        keywords: &["degree", "temp", "celsius", "grado", "grados"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "±",
        name: "Plus-Minus",
        keywords: &["plusminus", "math", "masmenos", "aprox"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "×",
        name: "Multiplication",
        keywords: &["multiply", "times", "por", "multiplicar"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "÷",
        name: "Division",
        keywords: &["divide", "dividir", "math"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "≠",
        name: "Not Equal",
        keywords: &["not equal", "different", "distinto", "diferente"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "≈",
        name: "Almost Equal",
        keywords: &["approx", "almost", "aproximado", "casi"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "∞",
        name: "Infinity",
        keywords: &["infinity", "forever", "infinito"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "©",
        name: "Copyright",
        keywords: &["copyright", "copy", "derechos"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "™",
        name: "Trade Mark",
        keywords: &["trademark", "tm", "marca"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "€",
        name: "Euro Sign",
        keywords: &["euro", "eur", "money", "dinero", "moneda"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "£",
        name: "Pound Sign",
        keywords: &["pound", "gbp", "libra", "moneda"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "¥",
        name: "Yen Sign",
        keywords: &["yen", "jpy", "cny", "moneda"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "🟢",
        name: "Green Circle",
        keywords: &["green", "online", "active", "verde", "activo", "circulo"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "🟡",
        name: "Yellow Circle",
        keywords: &["yellow", "away", "pending", "amarillo", "pendiente", "circulo"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "🔴",
        name: "Red Circle",
        keywords: &["red", "busy", "stop", "record", "rojo", "ocupado", "circulo"],
        category: "Symbols",
    },
    EmojiEntry {
        glyph: "🔵",
        name: "Blue Circle",
        keywords: &["blue", "info", "azul", "circulo"],
        category: "Symbols",
    },
];

pub fn parse_emoji_query(query: &str) -> Option<&str> {
    let trimmed = query.trim();
    let lower = trimmed.to_ascii_lowercase();
    for prefix in ["emoji:", "e:"] {
        if lower.starts_with(prefix) {
            return Some(trimmed[prefix.len()..].trim());
        }
    }
    None
}

fn fold_accents_lower(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let lower = ch.to_lowercase();
        for c in lower {
            let folded = match c {
                'á' | 'à' | 'ä' | 'â' => 'a',
                'é' | 'è' | 'ë' | 'ê' => 'e',
                'í' | 'ì' | 'ï' | 'î' => 'i',
                'ó' | 'ò' | 'ö' | 'ô' => 'o',
                'ú' | 'ù' | 'ü' | 'û' => 'u',
                'ñ' => 'n',
                other => other,
            };
            out.push(folded);
        }
    }
    out
}

fn score_emoji(needle: &str, entry: &EmojiEntry) -> Option<i32> {
    if entry.glyph == needle {
        return Some(300);
    }

    let name_low = fold_accents_lower(entry.name);
    let mut best: Option<i32> = None;

    if name_low == needle {
        best = Some(260);
    } else if name_low.starts_with(needle) {
        best = Some(200);
    } else if name_low.contains(needle) {
        best = Some(140);
    }

    for kw in entry.keywords {
        let kw_low = fold_accents_lower(kw);
        let sc = if kw_low == needle {
            Some(250)
        } else if kw_low.starts_with(needle) {
            Some(190)
        } else if kw_low.contains(needle) {
            Some(130)
        } else {
            None
        };
        if let Some(s) = sc {
            best = Some(best.map_or(s, |cur| cur.max(s)));
        }
    }

    let cat_low = fold_accents_lower(entry.category);
    if cat_low == needle {
        best = Some(best.map_or(120, |cur| cur.max(120)));
    } else if cat_low.starts_with(needle) {
        best = Some(best.map_or(95, |cur| cur.max(95)));
    }

    best
}

pub fn search_emojis(filter: &str, limit: usize) -> Vec<&'static EmojiEntry> {
    if limit == 0 {
        return Vec::new();
    }
    let needle = fold_accents_lower(filter.trim());
    if needle.is_empty() {
        return EMOJI_CATALOG.iter().take(limit).collect();
    }

    let mut scored: Vec<(i32, usize, &'static EmojiEntry)> = EMOJI_CATALOG
        .iter()
        .enumerate()
        .filter_map(|(idx, entry)| score_emoji(&needle, entry).map(|sc| (sc, idx, entry)))
        .collect();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().take(limit).map(|(_, _, e)| e).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn catalog_has_useful_size_and_unique_glyphs() {
        assert!(
            EMOJI_CATALOG.len() >= 140,
            "expected ~150 catalog entries, found {}",
            EMOJI_CATALOG.len()
        );
        let mut seen = HashSet::new();
        for entry in EMOJI_CATALOG {
            assert!(!entry.glyph.is_empty());
            assert!(!entry.name.is_empty());
            assert!(!entry.keywords.is_empty());
            assert!(
                seen.insert(entry.glyph),
                "duplicate glyph in EMOJI_CATALOG: {}",
                entry.glyph
            );
        }
    }

    #[test]
    fn parse_emoji_query_handles_prefixes_and_case() {
        assert_eq!(parse_emoji_query("e: fuego"), Some("fuego"));
        assert_eq!(parse_emoji_query("E:   rocket "), Some("rocket"));
        assert_eq!(parse_emoji_query("emoji: heart"), Some("heart"));
        assert_eq!(parse_emoji_query("e:"), Some(""));
        assert_eq!(parse_emoji_query("email"), None);
        assert_eq!(parse_emoji_query("b: github"), None);
    }

    #[test]
    fn search_emojis_matches_english_spanish_and_accents() {
        let fire_es = search_emojis("fuego", 5);
        assert_eq!(fire_es.first().map(|e| e.glyph), Some("🔥"));

        let fire_en = search_emojis("FIRE", 5);
        assert_eq!(fire_en.first().map(|e| e.glyph), Some("🔥"));

        let heart_accent = search_emojis("corazón", 5);
        assert_eq!(heart_accent.first().map(|e| e.glyph), Some("❤️"));

        let rocket = search_emojis("cohete", 5);
        assert_eq!(rocket.first().map(|e| e.glyph), Some("🚀"));

        let check = search_emojis("listo", 5);
        assert!(check.iter().any(|e| e.glyph == "✅"));

        let defaults = search_emojis("", 7);
        assert_eq!(defaults.len(), 7);
        assert_eq!(defaults[0].glyph, "🔥");
    }
}
