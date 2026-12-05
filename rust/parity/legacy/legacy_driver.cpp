// A/B parity and benchmark driver for the legacy C++ radio core.
//
// Links the untouched src/backend.cpp and drives its public statics and queue
// methods from the same seeded case files the Rust CLI reads, printing one
// JSON object per line. The queue's private state (mode, cycle, seen set) is
// reached by compiling backend.h with `private` as `public`: a harness-only
// trick that changes no layout and no code in the app itself.
//
//   legacy_driver parity <case.json>
//   legacy_driver bench <workload_dir> <iterations>
//   legacy_driver unicode
#include <QCoreApplication>
#include <QDeadlineTimer>
#include <QElapsedTimer>
#include <QFile>
#include <QHash>
#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QLocalSocket>
#include <QNetworkAccessManager>
#include <QNetworkReply>
#include <QObject>
#include <QPointer>
#include <QProcess>
#include <QSet>
#include <QStandardPaths>
#include <QVariant>
#include <cstdio>
#include <cstring>

#define private public
#include "backend.h"
#undef private

namespace {
QString bits(double d) {
    quint64 b;
    std::memcpy(&b, &d, 8);
    return QString::asprintf("%016llx", static_cast<unsigned long long>(b));
}

double fromBits(const QString &hex) {
    const quint64 b = hex.toULongLong(nullptr, 16);
    double d;
    std::memcpy(&d, &b, 8);
    return d;
}

void emitLine(const QJsonObject &o) {
    const QByteArray line = QJsonDocument(o).toJson(QJsonDocument::Compact);
    std::fwrite(line.constData(), 1, size_t(line.size()), stdout);
    std::fputc('\n', stdout);
}

QJsonObject trackJson(const Track &t) {
    return {{"id", t.id}, {"title", t.title}, {"artist", t.artist}, {"dur", bits(t.duration)}, {"fp", t.fromPlaylist}};
}

Track trackFrom(const QJsonObject &o) {
    Track t;
    t.id = o.value("id").toString();
    t.title = o.value("title").toString();
    t.artist = o.value("artist").toString();
    t.duration = fromBits(o.value("duration").toString());
    t.fromPlaylist = o.value("fromPlaylist").toBool();
    return t;
}

QJsonArray tracksJson(const QList<Track> &ts) {
    QJsonArray a;
    for (const auto &t : ts)
        a.append(trackJson(t));
    return a;
}

QJsonObject genreJson(const Genre &g) {
    return {{"title", g.title}, {"params", g.params}, {"section", g.section}, {"query", g.query}, {"region", g.region},
            {"playlist", g.playlist}};
}

Genre genreFrom(const QJsonObject &o) {
    Genre g;
    g.title = o.value("title").toString();
    g.params = o.value("params").toString();
    g.section = o.value("section").toString();
    g.query = o.value("query").toString();
    g.region = o.value("region").toString();
    g.playlist = o.value("playlist").toString();
    return g;
}

QJsonArray genresJson(const QList<Genre> &gs) {
    QJsonArray a;
    for (const auto &g : gs)
        a.append(genreJson(g));
    return a;
}

QJsonObject parseDoc(const QString &kind, const QByteArray &raw) {
    QJsonObject out{{"sec", "parse"}, {"kind", kind}};
    if (kind == "radio")
        out["tracks"] = tracksJson(Backend::parseRadio(raw));
    else if (kind == "search")
        out["tracks"] = tracksJson(Backend::parseSearch(raw));
    else if (kind == "entries")
        out["tracks"] = tracksJson(Backend::parseEntries(raw));
    else if (kind == "genres")
        out["genres"] = genresJson(Backend::parseGenres(raw));
    else if (kind == "genre_playlists")
        out["ids"] = QJsonArray::fromStringList(Backend::parseGenrePlaylists(raw));
    else {
        QJsonArray a;
        for (const auto &p : Backend::parsePlaylists(raw))
            a.append(QJsonObject{{"id", p.id}, {"title", p.title}, {"details", p.details}});
        out["playlists"] = a;
    }
    return out;
}

QJsonObject queueState(Backend &b) {
    QJsonArray queue, seen;
    for (const auto &t : b.m_queue)
        queue.append(t.id);
    for (const auto &k : b.m_seen)
        seen.append(k);
    return {{"queue", queue}, {"seen", seen}, {"empty_mixes", b.m_emptyMixes}, {"cycle", b.m_cycle},
            {"current_title", b.m_current.title}, {"current_artist", b.m_current.artist}};
}

int parity(const QString &path) {
    QFile f(path);
    if (!f.open(QIODevice::ReadOnly))
        return 2;
    const QJsonObject c = QJsonDocument::fromJson(f.readAll()).object();
    int i = 0;
    for (const auto &d : c.value("docs").toArray()) {
        const auto doc = d.toObject();
        auto out = parseDoc(doc.value("kind").toString(), QByteArray::fromBase64(doc.value("b64").toString().toLatin1()));
        out["i"] = i++;
        emitLine(out);
    }
    i = 0;
    for (const auto &k : c.value("keys").toArray()) {
        emitLine({{"sec", "key"}, {"i", i++}, {"key", Backend::songKey(trackFrom(k.toObject()))}});
    }
    i = 0;
    for (const auto &l : c.value("links").toArray()) {
        const QString link = l.toString();
        emitLine({{"sec", "link"}, {"i", i++}, {"is_link", Backend::isLink(link)}, {"id", Backend::linkId(link)}});
    }
    i = 0;
    for (const auto &m : c.value("merges").toArray()) {
        const auto merge = m.toObject();
        QList<Genre> catalog, genres;
        for (const auto &g : merge.value("catalog").toArray())
            catalog.append(genreFrom(g.toObject()));
        for (const auto &g : merge.value("genres").toArray())
            genres.append(genreFrom(g.toObject()));
        Backend::mergeGenres(catalog, genres, merge.value("region").toString());
        emitLine({{"sec", "merge"}, {"i", i++}, {"catalog", genresJson(catalog)}});
    }

    const QJsonObject q = c.value("queue").toObject();
    Backend b("/nonexistent/yt-dlp", "/nonexistent/mpv");
    b.m_current = trackFrom(q.value("current").toObject());
    for (const auto &id : q.value("disliked").toArray())
        b.m_disliked.insert(id.toString());
    QList<Track> seeds;
    for (const auto &s : q.value("seeds").toArray())
        seeds.append(trackFrom(s.toObject()));
    b.setSeeds(seeds);
    const QString mode = q.value("mode").toString();
    b.m_chain = mode == "chain";
    if (mode == "genre")
        b.m_genre.title = "genre";
    i = 0;
    for (const auto &o : q.value("ops").toArray()) {
        const auto op = o.toObject();
        QJsonObject out{{"sec", "queue"}, {"i", i++}, {"op", op.value("op")}};
        if (op.value("op").toString() == "next_seed") {
            out["id"] = b.nextSeed().id;
        } else {
            QList<Track> mix;
            for (const auto &t : op.value("mix").toArray())
                mix.append(trackFrom(t.toObject()));
            const auto before = b.m_queue.size();
            b.addRadio(trackFrom(op.value("seed").toObject()), mix);
            const bool random = b.m_chain && b.m_queue.size() == before && !mix.isEmpty();
            out["chain_seed"] = b.m_chainSeed.id;
            out["chain_random"] = random;
            if (random) {
                QJsonArray ids;
                for (const auto &t : mix)
                    ids.append(t.id);
                out["mix_ids"] = ids;
            }
        }
        const auto state = queueState(b);
        for (auto it = state.begin(); it != state.end(); ++it)
            out[it.key()] = it.value();
        emitLine(out);
    }
    return 0;
}

QByteArray readFile(const QString &path) {
    QFile f(path);
    f.open(QIODevice::ReadOnly);
    return f.readAll();
}

int bench(const QString &dir, int iterations) {
    const QByteArray radio = readFile(dir + "/radio.json"), search = readFile(dir + "/search.json"),
                     genres = readFile(dir + "/genres.json"), playlists = readFile(dir + "/playlists.json"),
                     entries = readFile(dir + "/entries.json");
    const QJsonObject script = QJsonDocument::fromJson(readFile(dir + "/queue.json")).object();
    QList<Track> seeds;
    for (const auto &s : script.value("seeds").toArray())
        seeds.append(trackFrom(s.toObject()));
    QList<QList<Track>> mixes;
    for (const auto &m : script.value("mixes").toArray()) {
        QList<Track> mix;
        for (const auto &t : m.toArray())
            mix.append(trackFrom(t.toObject()));
        mixes.append(mix);
    }
    Backend b("/nonexistent/yt-dlp", "/nonexistent/mpv");
    b.m_current.id = "zzzzzzzzzzz";

    QElapsedTimer timer;
    timer.start();
    qint64 checksum = 0;
    for (int it = 0; it < iterations; ++it) {
        QList<Track> all = Backend::parseRadio(radio) + Backend::parseSearch(search) + Backend::parseEntries(entries);
        for (const auto &t : all)
            checksum += Backend::songKey(t).toUtf8().size();
        checksum += all.size();
        QList<Genre> catalog;
        Backend::mergeGenres(catalog, Backend::parseGenres(genres), "US");
        checksum += catalog.size() + Backend::parsePlaylists(playlists).size()
            + Backend::parseGenrePlaylists(playlists).size();
        b.m_seen.clear();
        b.m_queue.clear();
        b.setSeeds(seeds);
        for (const auto &mix : mixes)
            b.addRadio(b.nextSeed(), mix);
        checksum += b.m_queue.size() + b.m_seen.size();
    }
    const qint64 ns = timer.nsecsElapsed();
    std::printf("{\"impl\":\"legacy_cpp\",\"iterations\":%d,\"checksum\":%lld,\"kernel_ms\":%.3f}\n", iterations,
                static_cast<long long>(checksum), double(ns) / 1e6);
    return 0;
}

// Per code point: QString::toLower, QChar::toCaseFolded, QChar::isSpace, as the Rust port must reproduce them.
int unicode() {
    for (char32_t c = 0; c <= 0x10FFFF; ++c) {
        if (c >= 0xD800 && c <= 0xDFFF)
            continue;
        const QString s = QString::fromUcs4(&c, 1);
        const QString lower = s.toLower();
        const char32_t fold = QChar::toCaseFolded(c);
        const bool space = QChar::isSpace(c);
        if (lower != s || fold != c || space) {
            QByteArray hex;
            for (char32_t u : lower.toUcs4())
                hex += QByteArray::number(quint32(u), 16) + ' ';
            std::printf("%x\t%s\t%x\t%d\n", unsigned(c), hex.trimmed().constData(), unsigned(fold), int(space));
        }
    }
    return 0;
}
} // namespace

int main(int argc, char **argv) {
    QCoreApplication app(argc, argv);
    QStandardPaths::setTestModeEnabled(true);
    const QStringList args = app.arguments();
    if (args.size() >= 3 && args[1] == "parity")
        return parity(args[2]);
    if (args.size() >= 4 && args[1] == "bench")
        return bench(args[2], args[3].toInt());
    if (args.size() >= 2 && args[1] == "unicode")
        return unicode();
    std::fprintf(stderr, "usage: legacy_driver parity <case> | bench <dir> <n> | unicode\n");
    return 2;
}
