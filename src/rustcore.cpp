// Backend's parsers and text functions on rust/drift-core, through the C ABI
// of rust/drift-ffi. Built instead of their C++ in backend.cpp when
// DRIFT_RUST_CORE is defined (rust/drift_rust.pri).
#include "backend.h"

#include <drift_core.h>

namespace {

// Valid while the QByteArray it was taken from lives.
DriftStr view(const QByteArray &utf8) {
    return {reinterpret_cast<const uint8_t *>(utf8.constData()), size_t(utf8.size())};
}

QString text(DriftStr s) {
    return QString::fromUtf8(reinterpret_cast<const char *>(s.ptr), qsizetype(s.len));
}

void takeString(void *ctx, DriftStr s) {
    *static_cast<QString *>(ctx) = text(s);
}

void addTrack(void *ctx, const DriftTrack *t) {
    Track track;
    track.id = text(t->id);
    track.title = text(t->title);
    track.artist = text(t->artist);
    track.duration = t->duration;
    track.fromPlaylist = t->from_playlist;
    static_cast<QList<Track> *>(ctx)->append(track);
}

QList<Track> tracks(int32_t kind, const QByteArray &json) {
    QList<Track> found;
    drift_parse_tracks(kind, reinterpret_cast<const uint8_t *>(json.constData()), size_t(json.size()), addTrack, &found);
    return found;
}

} // namespace

QList<Track> Backend::parseEntries(const QByteArray &json) {
    return tracks(DRIFT_ENTRIES, json);
}

QList<Track> Backend::parseRadio(const QByteArray &json) {
    return tracks(DRIFT_RADIO, json);
}

QList<Track> Backend::parseSearch(const QByteArray &json) {
    return tracks(DRIFT_SEARCH, json);
}

QList<Genre> Backend::parseGenres(const QByteArray &json) {
    QList<Genre> genres;
    auto add = [](void *ctx, const DriftGenre *g) {
        Genre genre;
        genre.title = text(g->title);
        genre.params = text(g->params);
        genre.section = text(g->section);
        static_cast<QList<Genre> *>(ctx)->append(genre);
    };
    drift_parse_genres(reinterpret_cast<const uint8_t *>(json.constData()), size_t(json.size()), add, &genres);
    return genres;
}

QList<Playlist> Backend::parsePlaylists(const QByteArray &json) {
    QList<Playlist> playlists;
    auto add = [](void *ctx, const DriftPlaylist *p) {
        static_cast<QList<Playlist> *>(ctx)->append({text(p->id), text(p->title), text(p->details)});
    };
    drift_parse_playlists(reinterpret_cast<const uint8_t *>(json.constData()), size_t(json.size()), add, &playlists);
    return playlists;
}

QStringList Backend::parseGenrePlaylists(const QByteArray &json) {
    QStringList ids;
    for (const auto &playlist : parsePlaylists(json))
        ids.append(playlist.id);
    return ids;
}

void Backend::mergeGenres(QList<Genre> &catalog, const QList<Genre> &genres, const QString &region) {
    // Only titles and sections cross; the plan says where each genre of the result comes from.
    QList<QByteArray> keep;
    auto titled = [&](const QList<Genre> &list) {
        QList<DriftTitled> out;
        for (const auto &genre : list) {
            keep << genre.title.toUtf8() << genre.section.toUtf8();
            out.append({view(keep.at(keep.size() - 2)), view(keep.constLast())});
        }
        return out;
    };
    keep.reserve(2 * (catalog.size() + genres.size()));
    const auto from = titled(catalog), added = titled(genres);
    struct Plan {
        const QList<Genre> &catalog, &genres;
        const QString &region;
        QList<Genre> merged;
    } plan{catalog, genres, region, {}};
    auto slot = [](void *ctx, bool isAdded, size_t i) {
        auto *p = static_cast<Plan *>(ctx);
        if (isAdded) {
            Genre genre = p->genres.at(qsizetype(i));
            genre.region = p->region;
            p->merged.append(genre);
        } else {
            p->merged.append(p->catalog.at(qsizetype(i)));
        }
    };
    drift_merge_genres(from.constData(), size_t(from.size()), added.constData(), size_t(added.size()), slot, &plan);
    catalog = plan.merged;
}

bool Backend::isLink(const QString &text) {
    const QByteArray utf8 = text.toUtf8();
    return drift_is_link(view(utf8));
}

QString Backend::songKey(const Track &track) {
    const QByteArray id = track.id.toUtf8(), title = track.title.toUtf8();
    QString key;
    drift_song_key(view(id), view(title), takeString, &key);
    return key;
}

QString Backend::linkId(const QString &link) {
    const QByteArray utf8 = link.toUtf8();
    QString id;
    drift_link_id(view(utf8), takeString, &id);
    return id;
}
