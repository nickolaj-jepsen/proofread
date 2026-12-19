# The package's wrapper runs this before it changes these variables for Proofread
# alone. crates/proofread-editor/src/environment.rs gives an editor that Proofread
# starts their old values. Empty is one that was not set.
export PROOFREAD_SESSION_LD_LIBRARY_PATH="${LD_LIBRARY_PATH+=$LD_LIBRARY_PATH}"
export PROOFREAD_SESSION_XDG_DATA_DIRS="${XDG_DATA_DIRS+=$XDG_DATA_DIRS}"
export PROOFREAD_SESSION_FONTCONFIG_FILE="${FONTCONFIG_FILE+=$FONTCONFIG_FILE}"
export PROOFREAD_SESSION_PROOFREAD_BUNDLED_PLUGINS="${PROOFREAD_BUNDLED_PLUGINS+=$PROOFREAD_BUNDLED_PLUGINS}"
export PROOFREAD_SESSION_PROOFREAD_REMOTE_HELPER="${PROOFREAD_REMOTE_HELPER+=$PROOFREAD_REMOTE_HELPER}"
