// The C ABI of rust/drift-ffi (src/lib.rs there says the same in Rust).
//
// Strings are UTF-8, a pointer and a length, never NUL-terminated. Results
// come back through a callback, one call per item; the strings it is given
// live only for that call, so copy them. Nothing crosses that needs freeing.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct DriftStr {
    const uint8_t *ptr; // may be null when len is 0
    size_t len;
} DriftStr;

typedef struct DriftTrack {
    DriftStr id;
    DriftStr title;
    DriftStr artist;
    double duration;
    bool from_playlist;
} DriftTrack;

typedef struct DriftGenre {
    DriftStr title;
    DriftStr params;
    DriftStr section;
} DriftGenre;

typedef struct DriftPlaylist {
    DriftStr id;
    DriftStr title;
    DriftStr details;
} DriftPlaylist;

typedef struct DriftTitled {
    DriftStr title;
    DriftStr section;
} DriftTitled;

enum { DRIFT_ENTRIES = 0, DRIFT_RADIO = 1, DRIFT_SEARCH = 2 };

typedef void (*DriftTrackFn)(void *ctx, const DriftTrack *track);
typedef void (*DriftGenreFn)(void *ctx, const DriftGenre *genre);
typedef void (*DriftPlaylistFn)(void *ctx, const DriftPlaylist *playlist);
typedef void (*DriftStrFn)(void *ctx, DriftStr text);
typedef void (*DriftSlotFn)(void *ctx, bool added, size_t index);

// parseEntries, parseRadio or parseSearch by kind; the number of tracks, -1 for an unknown kind.
ptrdiff_t drift_parse_tracks(int32_t kind, const uint8_t *json, size_t len, DriftTrackFn emit, void *ctx);
size_t drift_parse_genres(const uint8_t *json, size_t len, DriftGenreFn emit, void *ctx);
size_t drift_parse_playlists(const uint8_t *json, size_t len, DriftPlaylistFn emit, void *ctx);
bool drift_is_link(DriftStr text);
void drift_song_key(DriftStr id, DriftStr title, DriftStrFn emit, void *ctx);
void drift_link_id(DriftStr link, DriftStrFn emit, void *ctx);
// mergeGenres: emits each genre of the merged list in order, an index into genres if added, else into catalog.
void drift_merge_genres(const DriftTitled *catalog, size_t catalog_len, const DriftTitled *genres, size_t genres_len,
                        DriftSlotFn emit, void *ctx);

#ifdef __cplusplus
}
#endif
