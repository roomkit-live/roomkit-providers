# Agent vocal local avec Gemma 4 E4B

Depuis ce répertoire sur le Mac de l’essai, lancer

```sh
./agent.sh
```

Attendre « Prêt ». L’utilisateur parle en premier. Autoriser l’accès au micro dans Terminal si macOS le demande. Ctrl+C termine la session. L’annulation d’écho WebRTC est active par défaut. Utiliser `--casque` pour la désactiver si un casque est branché.

| Option | Effet |
|---|---|
| `--model CHEMIN` | Utilise un autre fichier GGUF compatible avec DuplexKit et le gabarit de dialogue. |
| `--test-echo` | Rejoue le comptage avec un écho simulé de 12 % retardé de 120 ms. Vérifie « bleu » et « Paris » et mesure le dernier bloc actif envoyé au haut-parleur simulé. |
| `--test` | Rejoue les fichiers de parole en temps réel avec une sortie silencieuse. Aucun périphérique audio ouvert. |
| `--trace` | Affiche les hypothèses de transcription, les décisions pendant la lecture et la position de coupure. Peut afficher des propos privés dans le terminal. |
| `--peripheriques` | Liste les entrées et sorties locales. |
| `--entree N --sortie N` | Choisit les périphériques par numéro. |

## Essai au micro

1. Demander « Compte de un à vingt lentement ». Dire « oui, oui » pendant le comptage. L’agent devrait continuer.
2. Dire « stop », attendre la coupure, puis demander « Quel est le dernier nombre que tu m’as dit ? ». Comparer la réponse avec ce qui a été entendu, y compris au-delà de dix. La ligne de l’agent se termine par « … » quand la réponse a été coupée et qu’une partie peut être confirmée.
3. Redemander le comptage. Interrompre avec « Stop, dis seulement le mot bleu ». Vérifier que la nouvelle consigne est suivie, puis poser une autre question.

## Fonctionnement

L’agent assemble les composants dans [agent.py](agent.py). Le [fournisseur](../../python/roomkit_providers/realtime/duplex.py) garde le micro ouvert. TEN-VAD conserve 480 ms d’audio avant la détection et laisse 840 ms de silence pour terminer la demande. Cohere Transcribe 2 reçoit des passages cumulatifs. Le modèle peut corriger ses hypothèses. Le [moteur Rust](../../crates/roomkit-providers-duplex-cpp/) pilote une instance isolée de DuplexKit et de duplex.cpp. Un contexte sert au dialogue, un autre évalue les interventions pendant la lecture.

Le [filtre français](../../python/roomkit_providers/realtime/_duplex_dialogue.py) laisse passer « oui, oui » et distingue « oui, mais… ». Un arrêt explicite interrompt la lecture dès sa transcription. Si Cohere révise les premiers mots, un « stop » isolé par la ponctuation après une courte interpellation suffit. Un arrêt seul laisse l’agent silencieux. Une demande qui suit « stop » est transmise au moteur. Une hypothèse provisoire doit être confirmée par une seconde décision avec le même début de demande. L’agent utilise le mode interruptible du canal (`full_duplex=False`) afin que RoomKit vide la sortie et signale la position lue.

Si la parole commence pendant les derniers mots de la réponse, le provider continue de filtrer l’écho et les acquiescements. Une fois la lecture terminée, il traite la demande finale sans attendre de décision de chevauchement. « Ok, tu peux continuer » permet ainsi de reprendre au nombre suivant dès la première demande.

L’exemple autorise 128 jetons par réponse pour permettre un comptage de un à trente en toutes lettres. Phonon synthétise la réponse entière avant la lecture. Une seconde instance Cohere transcrit cette sortie avec `word_timestamps=True`. À la coupure, le moteur conserve le texte original jusqu’au dernier mot dont la fin précède ou égale la position de lecture. En l’absence d’une position ou d’un alignement fiable, le préfixe peut être vide. Les horodatages restent des estimations. Le décalage entre « dix » et « onze » peut donc encore survenir.

## Changer de composant

```python
from roomkit_providers.realtime.duplex import DuplexProvider
from roomkit_providers.realtime.duplex_cpp import DuplexCppEngine

engine = DuplexCppEngine(model=gguf, library=libduplex, kit=duplexkit)
provider = DuplexProvider(engine, stt, tts, vad, aligner=aligner, transport=transport)
```

- Passer le même transport au provider et au canal pour une sortie avec mémoire tampon. Le transport doit confirmer les blocs lus via `on_audio_played` et indiquer le nombre d’octets lus dans `played_bytes`, y compris pour un bloc silencieux. La confirmation du dernier bloc ou `playback_ended` clôt la lecture. Sans ce paramètre, le provider suppose une sortie synchrone et attend la décision sur toute parole détectée en cours de lecture.
- Un nouveau début de parole annule un segment abandonné par le VAD. Les passages de plus de 30 secondes dépassent la capacité du transcripteur MLX. Le provider les écarte et signale une erreur de durée.
- Fournir un `STTProvider` capable de transcrire des passages PCM16 mono à 16 kHz. L’aligneur facultatif doit fournir les champs `word` et `end` en secondes.
- Le `TTSProvider` fournit du PCM16 mono à fréquence stable. Le fournisseur adapte la sortie à 24 kHz.
- Un autre moteur doit implémenter [DuplexEngine](../../python/roomkit_providers/realtime/duplex.py) et gérer les révisions, les décisions de chevauchement et la correction de mémoire. Pour un `AIProvider` stateless de RoomKit, utiliser `DuplexAIEngine(provider)` à la place de `DuplexCppEngine`. Cet adaptateur envoie uniquement les demandes finales, conserve 12 tours par défaut et corrige l’historique après la coupure. Il attend la fin de la nouvelle demande sauf en cas d’arrêt explicite. Le choix du modèle détermine où sont traités les textes. Le lanceur fourni demeure local.
- Le demandeur ferme les composants injectés après la session. L’exemple utilise `AsyncExitStack`. La politique de dialogue est en français, avec une session à la fois et sans outils.

## Environnement local

Le lanceur macOS charge le SDK Python dans le dépôt voisin `roomkit` et utilise deux répertoires de ressources. Leur chemin absolu est configurable avec `KV_ASSETS` et `KV_MODELS`. Le réseau est bloqué pour le processus et ses enfants. Le lanceur n’écrit aucun enregistrement du micro. Les poids, les environnements, les bibliothèques compilées et les extraits WAV restent hors de Git.

- `local-trial` contient `.venv` avec RoomKit, Phonon, sherpa-onnx, numpy et soxr, `.mic-deps` pour sounddevice et WebRTC, `.venv-cohere` avec mlx-audio 0.6.12, les répertoires `cohere-2` et `phonon`, `ten-vad.onnx` et les WAV de test dans `samples`. Le préchauffage utilise `samples/paris.wav`.
- `kv-models` pointe vers l’étude locale avec `gemma-4-E4B_q4_0-it.gguf`, [DuplexKit](https://github.com/pic-jpn/DuplexKit/tree/0a6fb8b3a62e94543b83bb492579aa34e2134eb5) dans `DuplexKit`, [duplex.cpp](https://github.com/pic-jpn/duplex.cpp/tree/e377b7b9acc23400eaf98072641b19a3e0c40d5b) compilé dans `build/libduplex.dylib`, et les WAV `samples/oui.wav` et `samples/fin.wav` pour le test.
- Le module Python natif de cette branche doit être recompilé avec la prise en charge des mots. Pour le reconstruire localement depuis la racine du dépôt avec les dépendances en cache, utiliser

```sh
export PYO3_PYTHON="$PWD/../local-trial/.venv/bin/python"
export PYO3_BUILD_EXTENSION_MODULE=1 CARGO_PROFILE_DEV_DEBUG=0 CARGO_INCREMENTAL=0
cargo rustc --offline --locked --manifest-path bindings/python/Cargo.toml \
  --features pyo3/extension-module --lib -- -C link-arg=-undefined -C link-arg=dynamic_lookup
cp bindings/python/target/debug/lib_native.dylib python/roomkit_providers/_native.abi3.so
```

Le scénario `--test` exécute les modèles locaux et le canal RoomKit avec un transport simulé qui confirme la lecture de chaque bloc. La précision de l’alignement réel varie selon le locuteur, le bruit et la sortie audio.
