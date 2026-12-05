#include "backend.h"
#include "process.h"

#include <QJsonArray>
#include <QJsonDocument>
#include <QJsonObject>
#include <QNetworkRequest>
#include <QRandomGenerator>
#include <QRegularExpression>
#include <QSettings>
#include <QTimer>
#include <algorithm>
#include <chrono>
#include <utility>

namespace {
// Fetch more radio once fewer tracks than this are waiting.
constexpr int kLowWater = 5;
// Related tracks taken from each playlist song's mix before the next song.
constexpr int kRadioPerSeed = 5;
// A song's radio hops from mix to mix; this many tracks from each mix before
// hopping keeps it close to the song it started from.
constexpr int kChainPerSeed = 10;
// A mood or genre's radio returns to its curated songs sooner, so its mixes don't drift out of it.
constexpr int kGenreRadioPerSeed = 2;
// Curated playlists of a mood or genre whose songs lead its radio; a category page has a dozen or more.
constexpr int kGenrePlaylists = 3;
// YouTube Music lists the moods and genres popular where the user is; these countries' are added to them.
// The US catalog has the ones a smaller one leaves out, such as hip-hop and R&B.
const QStringList kRegions{"US"};
// YouTube Music's search filters for playlists it made and for users' playlists.
constexpr char kFeaturedPlaylists[] = "EgeKAQQoADgBagwQDhAKEAMQBRAJEAQ%3D";
constexpr char kCommunityPlaylists[] = "EgeKAQQoAEABagwQDhAKEAMQBRAJEAQ%3D";
// Both kinds at once, for the window's list.
constexpr char kAllPlaylists[] = "Eg-KAQwIABAAGAAgACgBMABqChAEEAMQCRAFEAo%3D";
// Genres YouTube Music's catalog doesn't have, played from a search for their playlists.
struct MoreGenre {
    const char *title; // translated
    const char *query;
};
constexpr MoreGenre kMoreGenres[] = {
    {QT_TRANSLATE_NOOP("Backend", "Phonk"), "phonk"},
    {QT_TRANSLATE_NOOP("Backend", "Synthwave"), "synthwave"},
    {QT_TRANSLATE_NOOP("Backend", "Lo-fi"), "lofi hip hop"},
    {QT_TRANSLATE_NOOP("Backend", "Vaporwave"), "vaporwave"},
    {QT_TRANSLATE_NOOP("Backend", "Drum & bass"), "drum and bass"},
    {QT_TRANSLATE_NOOP("Backend", "Techno"), "techno"},
    {QT_TRANSLATE_NOOP("Backend", "Trip-hop"), "trip hop"},
    {QT_TRANSLATE_NOOP("Backend", "Ambient"), "ambient"},
    {QT_TRANSLATE_NOOP("Backend", "Shoegaze"), "shoegaze"},
    {QT_TRANSLATE_NOOP("Backend", "Post-punk"), "post-punk"},
    {QT_TRANSLATE_NOOP("Backend", "Emo"), "emo"},
    {QT_TRANSLATE_NOOP("Backend", "Hyperpop"), "hyperpop"},
    {QT_TRANSLATE_NOOP("Backend", "City pop"), "city pop"},
    {QT_TRANSLATE_NOOP("Backend", "Bossa nova"), "bossa nova"},
    {QT_TRANSLATE_NOOP("Backend", "Russian rock"), "русский рок"},
    {QT_TRANSLATE_NOOP("Backend", "Russian hip-hop"), "русский рэп"},
};
// Consecutive failures (mix lookups, or tracks that won't play) before we say so.
constexpr int kMaxFailures = 3;
// Tracks P can walk back through.
constexpr int kHistory = 20;
// Upcoming tracks whose stream links are resolved ahead, so skipping through them starts each at once.
constexpr int kPrefetch = 3;
// YouTube's stream links expire after about six hours; a skip still finds an old one alive.
constexpr std::chrono::hours kStreamLife{2};
// Pulls each track toward one loudness, about the -14 LUFS YouTube's own player aims for.
// loudnorm levels better but costs mpv 50 MB and a resample to 192 kHz; this costs 17 MB.
constexpr char kNormalize[] = "dynaudnorm=r=0.15";

QString watchUrl(const QString &id) { return "https://www.youtube.com/watch?v=" + id; }

// YouTube Music's own API, for radio and search. yt-dlp only reaches
// YouTube's mixes and search, which drift into lyric videos and memes;
// YouTube Music's stay on songs. The client version is any recent web one;
// the endpoint checks only its shape.
QNetworkRequest musicRequest(const QString &endpoint) {
    QNetworkRequest request(QUrl("https://music.youtube.com/youtubei/v1/" + endpoint + "?prettyPrint=false"));
    request.setHeader(QNetworkRequest::ContentTypeHeader, "application/json");
    request.setRawHeader("Origin", "https://music.youtube.com");
    request.setTransferTimeout(15000);
    return request;
}

// "hl" is the language of the names in the answer; search and radio are parsed in English.
// "gl" is the country whose catalog it is; without it YouTube Music goes by the address.
QByteArray musicBody(QJsonObject body, const QString &language = "en", const QString &region = {}) {
    QJsonObject client{{"clientName", "WEB_REMIX"}, {"clientVersion", "1.20250101.01.00"}, {"hl", language}};
    if (!region.isEmpty())
        client.insert("gl", region);
    body.insert("context", QJsonObject{{"client", client}});
    return QJsonDocument(body).toJson(QJsonDocument::Compact);
}

void drop(QPointer<QNetworkReply> &reply, QObject *receiver) {
    if (!reply)
        return;
    reply->disconnect(receiver);
    reply->abort();
    reply->deleteLater();
    reply = nullptr;
}

#ifndef DRIFT_RUST_CORE // only the parsers below use these
QString runs(const QJsonValue &text) {
    QString joined;
    for (const auto &run : text.toObject().value("runs").toArray())
        joined += run.toObject().value("text").toString();
    return joined;
}

void collectRenderers(const QJsonValue &value, const QString &type, QList<QJsonObject> &found) {
    if (value.isArray()) {
        for (const auto &item : value.toArray())
            collectRenderers(item, type, found);
    } else if (value.isObject()) {
        const auto object = value.toObject();
        if (object.contains(type))
            found.append(object.value(type).toObject());
        else
            for (const auto &child : object)
                collectRenderers(child, type, found);
    }
}

// The text of a search row's column: 0 its title, 1 its details.
QString flexColumn(const QJsonObject &renderer, int i) {
    return runs(renderer.value("flexColumns").toArray().at(i).toObject()
                    .value("musicResponsiveListItemFlexColumnRenderer").toObject().value("text"));
}

int seconds(const QString &clock) {
    int total = 0;
    for (const auto &part : clock.split(':'))
        total = total * 60 + part.toInt();
    return total;
}
#endif

QString lastLine(const QByteArray &output) {
    const auto lines = QString::fromUtf8(output).trimmed().split('\n');
    return QString(lines.last()).remove(QRegularExpression("^ERROR:\\s*")).trimmed();
}
}

QVariantMap Track::toMap() const {
    if (id.isEmpty())
        return {};
    return {{"id", id}, {"title", title}, {"artist", artist}, {"duration", duration}, {"fromPlaylist", fromPlaylist}};
}

Backend::Backend(const QString &ytdlp, const QString &mpv, QObject *parent)
    : QObject(parent), m_ytdlp(ytdlp), m_mpv(mpv) {
    QSettings settings;
    m_playlistUrl = settings.value("playlistUrl").toString();
    m_volume = std::clamp(settings.value("volume", 80).toInt(), 0, 100);
    m_normalize = settings.value("normalize", true).toBool();
    const QStringList disliked = settings.value("disliked").toStringList();
    m_disliked = QSet<QString>(disliked.begin(), disliked.end());
    m_mpv.command({"set_property", "volume", m_volume});
    m_mpv.command({"set_property", "af", m_normalize ? kNormalize : ""});

    hideConsole(m_fetch);
    hideConsole(m_resolve);

    connect(&m_fetch, &QProcess::finished, this, &Backend::playlistLoaded);
    connect(&m_fetch, &QProcess::errorOccurred, this, [this](QProcess::ProcessError error) {
        if (error != QProcess::FailedToStart)
            return;
        m_loadingPlaylist = false;
        setStatus({});
#ifdef Q_OS_MACOS
        setError(tr("yt-dlp isn't installed. Install it with: brew install yt-dlp"));
#else
        setError(tr("yt-dlp isn't installed. Install it with: omarchy-pkg-add yt-dlp"));
#endif
    });

    connect(&m_resolve, &QProcess::finished, this, [this](int code, QProcess::ExitStatus status) {
        const QString url = QString::fromUtf8(m_resolve.readAllStandardOutput()).section('\n', 0, 0).trimmed();
        const QString id = std::exchange(m_resolvingId, {});
        if (std::exchange(m_resolveKilled, false))
            resolveNext();
        else
            streamResolved(id, code == 0 && status == QProcess::NormalExit && url.startsWith("http") ? url : QString());
    });
    connect(&m_resolve, &QProcess::errorOccurred, this, [this](QProcess::ProcessError error) {
        // No finished signal follows a failed start; without this a waiting track would never play.
        if (error == QProcess::FailedToStart)
            streamResolved(std::exchange(m_resolvingId, {}), {});
    });

    connect(&m_mpv, &Mpv::failed, this, [this](const QString &message) { setError(message); });
    connect(&m_mpv, &Mpv::ended, this, &Backend::trackEnded);
    connect(&m_mpv, &Mpv::propertyChanged, this, [this](const QString &name, const QVariant &value) {
        if (name == "time-pos") {
            // mpv reports many times a second; the window only shows seconds.
            const int position = value.isNull() ? 0 : int(value.toDouble());
            if (!value.isNull() && m_resumeAt > 0)
                seekTo(std::exchange(m_resumeAt, 0));
            if (position > 0) {
                m_playFailures = 0;
                if (m_errorClearsOnPlay)
                    setError({});
            }
            if (position != m_position) {
                m_position = position;
                emit positionChanged();
                if (position > 0)
                    resolveNext();
            }
        } else if (name == "duration" && !value.isNull() && int(value.toDouble()) != m_duration) {
            m_duration = int(value.toDouble());
            emit durationChanged();
        } else if (name == "pause" && value.toBool() != m_paused) {
            m_paused = value.toBool();
            emit playingChanged();
        } else if (name == "volume" && !value.isNull() && qRound(value.toDouble()) != m_volume) {
            m_volume = qRound(value.toDouble());
            emit volumeChanged();
        }
    });
}

Backend::~Backend() {
    if (!m_current.id.isEmpty())
        QSettings().setValue("last/position", std::max(m_position, m_resumeAt));
    for (QNetworkReply *reply : {m_mixReply.data(), m_searchReply.data(), m_genresReply.data(), m_genreReply.data()}) {
        if (reply) {
            reply->disconnect(this);
            reply->abort();
        }
    }
    for (QProcess *process : {&m_fetch, &m_resolve}) {
        process->disconnect(this);
        if (process->state() != QProcess::NotRunning) {
            process->kill();
            process->waitForFinished(1000);
        }
    }
}

QVariantList Backend::upcoming() const {
    QVariantList list;
    for (const auto &track : m_queue)
        list.append(track.toMap());
    return list;
}

QVariantList Backend::results() const {
    QVariantList list;
    for (const auto &track : m_results)
        list.append(track.toMap());
    return list;
}

QVariantList Backend::playlists() const {
    QVariantList list;
    for (const auto &playlist : m_playlists)
        list.append(QVariantMap{{"id", playlist.id}, {"title", playlist.title}, {"details", playlist.details}});
    return list;
}

QVariantList Backend::genres() const {
    QList<std::pair<QString, QVariantList>> sections;
    for (int i = 0; i < m_genres.size(); ++i) {
        if (sections.isEmpty() || sections.last().first != m_genres.at(i).section)
            sections.append({m_genres.at(i).section, {}});
        sections.last().second.append(QVariantMap{{"title", m_genres.at(i).title}, {"index", i}});
    }
    // Drift's own come after, numbered on from the catalog's, and show even when it won't load.
    sections.append({tr("More genres"), {}});
    for (int i = 0; i < int(std::size(kMoreGenres)); ++i)
        sections.last().second.append(QVariantMap{{"title", tr(kMoreGenres[i].title)}, {"index", int(m_genres.size()) + i}});
    QVariantList list;
    for (const auto &[title, genres] : std::as_const(sections))
        list.append(QVariantMap{{"title", title}, {"genres", genres}});
    return list;
}

void Backend::setLanguage(const QString &language) {
    if (language == m_language)
        return;
    m_language = language;
    // The names were in the old language; a catalog that was loaded, or loading, comes again in the new one.
    const bool loaded = !m_genres.isEmpty() || m_genresReply;
    drop(m_genresReply, this);
    m_catalog.clear();
    m_genres.clear();
    emit genresChanged();
    if (loaded)
        loadGenres();
}

#ifndef DRIFT_RUST_CORE // rustcore.cpp has these on rust/drift-core
QList<Track> Backend::parseEntries(const QByteArray &json) {
    QList<Track> tracks;
    static const QRegularExpression topic(" - Topic$");
    const auto entries = QJsonDocument::fromJson(json).object().value("entries").toArray();
    for (const auto &value : entries) {
        const auto entry = value.toObject();
        Track track;
        track.id = entry.value("id").toString();
        track.title = entry.value("title").toString();
        track.artist = entry.value("channel").toString();
        if (track.artist.isEmpty())
            track.artist = entry.value("uploader").toString();
        track.artist.remove(topic);
        track.duration = entry.value("duration").toDouble();
        track.fromPlaylist = true;
        // Private and deleted videos stay in playlists as "[Private video]".
        if (track.id.isEmpty() || track.title.isEmpty() || (track.title.startsWith('[') && track.title.endsWith(']')))
            continue;
        tracks.append(track);
    }
    return tracks;
}

QList<Track> Backend::parseRadio(const QByteArray &json) {
    QList<QJsonObject> renderers;
    collectRenderers(QJsonDocument::fromJson(json).object(), "playlistPanelVideoRenderer", renderers);
    QList<Track> tracks;
    for (const auto &renderer : std::as_const(renderers)) {
        Track track;
        track.id = renderer.value("videoId").toString();
        track.title = runs(renderer.value("title"));
        // "Shakira & Burna Boy • 1.3B views • 8.8M likes"
        track.artist = runs(renderer.value("longBylineText")).section(QString::fromUtf8(" • "), 0, 0);
        track.duration = seconds(runs(renderer.value("lengthText")));
        if (!track.id.isEmpty() && !track.title.isEmpty())
            tracks.append(track);
    }
    return tracks;
}

QList<Track> Backend::parseSearch(const QByteArray &json) {
    QList<QJsonObject> renderers;
    collectRenderers(QJsonDocument::fromJson(json).object(), "musicResponsiveListItemRenderer", renderers);
    QList<Track> tracks;
    for (const auto &renderer : std::as_const(renderers)) {
        auto column = [&](int i) { return flexColumn(renderer, i); };
        Track track;
        track.id = renderer.value("playlistItemData").toObject().value("videoId").toString();
        track.title = column(0);
        // "Кино • Группа крови • 4:45": artist, album, length.
        const QStringList details = column(1).split(QString::fromUtf8(" • "));
        track.artist = details.first();
        if (details.size() > 1 && details.last().contains(':'))
            track.duration = seconds(details.last());
        if (!track.id.isEmpty() && !track.title.isEmpty())
            tracks.append(track);
    }
    return tracks;
}

QList<Genre> Backend::parseGenres(const QByteArray &json) {
    // One grid per section, its header the section's name, a button per mood or genre.
    QList<QJsonObject> grids;
    collectRenderers(QJsonDocument::fromJson(json).object(), "gridRenderer", grids);
    QList<Genre> genres;
    for (const auto &grid : std::as_const(grids)) {
        const QString section = runs(grid.value("header").toObject().value("gridHeaderRenderer").toObject().value("title"));
        QList<QJsonObject> buttons;
        collectRenderers(grid.value("items"), "musicNavigationButtonRenderer", buttons);
        for (const auto &button : std::as_const(buttons)) {
            Genre genre;
            genre.title = runs(button.value("buttonText"));
            genre.params = button.value("clickCommand").toObject().value("browseEndpoint").toObject().value("params").toString();
            genre.section = section;
            if (!genre.title.isEmpty() && !genre.params.isEmpty())
                genres.append(genre);
        }
    }
    return genres;
}

QList<Playlist> Backend::parsePlaylists(const QByteArray &json) {
    // A genre's page has cards, a search has rows; both link to the playlist's page.
    const QJsonObject root = QJsonDocument::fromJson(json).object();
    QList<QJsonObject> cards, rows;
    collectRenderers(root, "musicTwoRowItemRenderer", cards);
    collectRenderers(root, "musicResponsiveListItemRenderer", rows);
    auto browseId = [](const QJsonValue &endpoint) {
        return endpoint.toObject().value("browseEndpoint").toObject().value("browseId").toString();
    };
    QList<Playlist> playlists;
    auto add = [&](const QString &page, const QString &title, const QString &details) {
        // A playlist's page is "VL" and its id; albums, artists and songs share the shelves.
        const QString id = page.mid(2);
        const auto same = [&](const Playlist &other) { return other.id == id; };
        if (page.startsWith("VL") && !id.isEmpty() && std::none_of(playlists.cbegin(), playlists.cend(), same))
            playlists.append({id, title, details});
    };
    for (const auto &card : std::as_const(cards)) {
        QString page = browseId(card.value("navigationEndpoint"));
        if (page.isEmpty())
            page = browseId(card.value("title").toObject().value("runs").toArray().at(0).toObject().value("navigationEndpoint"));
        add(page, runs(card.value("title")), runs(card.value("subtitle")));
    }
    for (const auto &row : std::as_const(rows)) {
        // "Playlist • Phonk Wave • 1.2M views": the kind says nothing in a list of playlists.
        QStringList details = flexColumn(row, 1).split(QString::fromUtf8(" • "), Qt::SkipEmptyParts);
        if (!details.isEmpty() && details.first() == "Playlist")
            details.removeFirst();
        add(browseId(row.value("navigationEndpoint")), flexColumn(row, 0), details.join(QString::fromUtf8(" • ")));
    }
    return playlists;
}

QStringList Backend::parseGenrePlaylists(const QByteArray &json) {
    QStringList ids;
    for (const auto &playlist : parsePlaylists(json))
        ids.append(playlist.id);
    return ids;
}

void Backend::mergeGenres(QList<Genre> &catalog, const QList<Genre> &genres, const QString &region) {
    for (Genre genre : genres) {
        const auto same = [&](const Genre &other) { return other.title.compare(genre.title, Qt::CaseInsensitive) == 0; };
        if (std::any_of(catalog.cbegin(), catalog.cend(), same))
            continue;
        genre.region = region;
        // After the last of its section, or a new section at the end.
        auto at = std::find_if(catalog.crbegin(), catalog.crend(), [&](const Genre &other) { return other.section == genre.section; });
        catalog.insert(at == catalog.crend() ? catalog.size() : catalog.crend() - at, genre);
    }
}

bool Backend::isLink(const QString &text) {
    const QString trimmed = text.trimmed();
    return trimmed.startsWith("http://") || trimmed.startsWith("https://") || trimmed.contains("list=");
}

// The same song often comes back as an official video, a lyric video, and an
// audio upload; this key ignores the "Artist - " prefix and the "(Official
// Video)" tags so the radio plays it once.
QString Backend::songKey(const Track &track) {
    QString title = track.title.toLower();
    const int dash = title.indexOf(" - ");
    if (dash >= 0)
        title = title.mid(dash + 3);
    static const QRegularExpression tags(R"(\s*[\(\[][^\)\]]*[\)\]])");
    title = title.remove(tags).simplified();
    return title.isEmpty() ? track.id : title;
}

// The link comes from outside (a web page, Discord), so only a real video id gets through.
QString Backend::linkId(const QString &link) {
    static const QRegularExpression pattern(R"(^drift://play/([A-Za-z0-9_-]{11})/?$)",
                                            QRegularExpression::CaseInsensitiveOption);
    return pattern.match(link.trimmed()).captured(1);
}
#endif // DRIFT_RUST_CORE

void Backend::setSeeds(const QList<Track> &seeds) {
    m_seeds = seeds;
    m_seedOrder.clear();
    for (int i = 0; i < m_seeds.size(); ++i)
        m_seedOrder.append(i);
    m_seedCursor = m_seedOrder.size();
    m_cycle = -1;
    m_emptyMixes = 0;
}

Track Backend::nextSeed() {
    if (m_seedCursor >= m_seedOrder.size()) {
        std::shuffle(m_seedOrder.begin(), m_seedOrder.end(), *QRandomGenerator::global());
        m_seedCursor = 0;
        // Every playlist song has led the radio once; let them play again.
        if (++m_cycle > 0)
            for (const auto &seed : std::as_const(m_seeds))
                m_seen.remove(songKey(seed));
    }
    return m_seeds.at(m_seedOrder.at(m_seedCursor++));
}

void Backend::addRadio(const Track &seed, const QList<Track> &mix) {
    int added = 0;
    const int perSeed = m_chain ? kChainPerSeed : !m_genre.title.isEmpty() ? kGenreRadioPerSeed : kRadioPerSeed;
    for (const auto &track : mix) {
        if (added == perSeed)
            break;
        const QString key = songKey(track);
        if (track.id == seed.id && m_current.id == track.id && m_current.title.isEmpty()) {
            // A track from a drift:// link started as an id alone; its own mix names it.
            m_current.title = track.title;
            m_current.artist = track.artist;
            m_seen.insert(key);
            emit currentChanged();
        }
        if (track.id == seed.id || m_seen.contains(key) || m_disliked.contains(track.id))
            continue;
        m_seen.insert(key);
        m_queue.append(track);
        ++added;
    }
    // A song's radio goes on from the newest track it found, or, when this
    // mix had nothing new, from somewhere else in it, so it never gets stuck.
    // Once a whole pass over the playlist found nothing new, its radio may repeat.
    m_emptyMixes = added > 0 || m_chain ? 0 : m_emptyMixes + 1;
    if (m_emptyMixes > 0 && m_emptyMixes >= m_seeds.size()) {
        m_seen.clear();
        m_emptyMixes = 0;
    }
    if (m_chain && added > 0)
        m_chainSeed = m_queue.last();
    else if (m_chain && !mix.isEmpty())
        m_chainSeed = mix.at(QRandomGenerator::global()->bounded(int(mix.size())));
    queueChanged();
}

void Backend::reset() {
    m_loadingPlaylist = false;
    if (m_fetch.state() != QProcess::NotRunning) {
        m_fetch.kill();
        m_fetch.waitForFinished(1000);
    }
    abortMix();
    drop(m_genreReply, this);
    m_genrePlaylists.clear();
    m_genreSeeds.clear();
    if (!std::exchange(m_genre, {}).title.isEmpty())
        emit genreChanged();
    m_seeds.clear();
    m_queue.clear();
    m_seen.clear();
    m_chain = false;
    m_failures = 0;
    m_waiting = false;
    m_resuming = false;
    setError({});
    emit upcomingChanged();
}

void Backend::submit(const QString &text) {
    if (isLink(text))
        start(text);
    else
        search(text);
}

void Backend::search(const QString &input) {
    const QString query = input.trimmed();
    if (query.isEmpty())
        return;
    drop(m_searchReply, this);
    drop(m_playlistSearchReply, this);
    setError({});
    setStatus(tr("Searching…"));
    // Songs and playlists come in separately; the old search's of either mustn't sit beside the new one's.
    m_query = query;
    m_results.clear();
    m_playlists.clear();
    // Said once both are in.
    auto nothingFound = [this] {
        if (!m_searchReply && !m_playlistSearchReply && m_results.isEmpty() && m_playlists.isEmpty())
            setStatus(tr("Nothing found."));
    };
    // The "params" value is YouTube Music's own "Songs" filter.
    m_searchReply = m_network.post(musicRequest("search"),
                                   musicBody({{"query", query}, {"params", "EgWKAQIIAWoKEAkQBRAKEAMQBA%3D%3D"}}));
    connect(m_searchReply, &QNetworkReply::finished, this, [this, nothingFound] {
        QNetworkReply *reply = std::exchange(m_searchReply, nullptr);
        reply->deleteLater();
        setStatus({});
        if (reply->error() != QNetworkReply::NoError) {
            setError(tr("Couldn't search YouTube Music: %1").arg(reply->errorString()));
            return;
        }
        m_results = parseSearch(reply->readAll());
        nothingFound();
        emit resultsChanged();
    });
    m_playlistSearchReply = m_network.post(musicRequest("search"), musicBody({{"query", query}, {"params", kAllPlaylists}}));
    connect(m_playlistSearchReply, &QNetworkReply::finished, this, [this, nothingFound] {
        QNetworkReply *reply = std::exchange(m_playlistSearchReply, nullptr);
        reply->deleteLater();
        // The songs' search says what went wrong; the playlists are an extra.
        if (reply->error() == QNetworkReply::NoError)
            m_playlists = parsePlaylists(reply->readAll());
        nothingFound();
        emit resultsChanged();
    });
}

void Backend::clearResults() {
    // Playlists still on their way would bring the results back after a song was picked.
    drop(m_playlistSearchReply, this);
    m_results.clear();
    m_playlists.clear();
    emit resultsChanged();
}

void Backend::playSimilar(int index) {
    if (index < 0 || index >= m_results.size())
        return;
    playSong(m_results.at(index));
}

void Backend::loadGenres() {
    if (!m_genres.isEmpty() || m_genresReply)
        return;
    // The user's own region first, so its genres lead their sections.
    m_catalogRegions = QStringList{QString()} + kRegions;
    m_catalog.clear();
    fetchCatalog();
    emit genresChanged();
}

// The catalogs load one after another, and the window gets them all at once.
void Backend::fetchCatalog() {
    const QString region = m_catalogRegions.takeFirst();
    m_genresReply = m_network.post(musicRequest("browse"), musicBody({{"browseId", "FEmusic_moods_and_genres"}},
                                                                     m_language.isEmpty() ? "en" : m_language, region));
    connect(m_genresReply, &QNetworkReply::finished, this, [this, region] {
        QNetworkReply *reply = std::exchange(m_genresReply, nullptr);
        reply->deleteLater();
        if (reply->error() == QNetworkReply::NoError)
            mergeGenres(m_catalog, parseGenres(reply->readAll()), region);
        if (!m_catalogRegions.isEmpty()) {
            fetchCatalog();
            return;
        }
        // One region that won't load leaves the others; none at all is worth saying.
        if (m_catalog.isEmpty())
            setError(reply->error() != QNetworkReply::NoError
                         ? tr("Couldn't load moods and genres: %1").arg(reply->errorString())
                         : tr("YouTube Music returned no moods or genres."));
        m_genres = std::exchange(m_catalog, {});
        emit genresChanged();
    });
}

void Backend::playGenre(int index) {
    if (index >= 0 && index < m_genres.size())
        startGenre(m_genres.at(index));
    else if (const int more = index - int(m_genres.size()); more >= 0 && more < int(std::size(kMoreGenres)))
        startGenre({tr(kMoreGenres[more].title), {}, {}, kMoreGenres[more].query, {}, {}});
}

void Backend::playQuery(const QString &input) {
    const QString query = input.trimmed();
    if (!query.isEmpty())
        startGenre({query.left(1).toUpper() + query.mid(1), {}, {}, query, {}, {}});
}

void Backend::playPlaylist(int index) {
    if (index >= 0 && index < m_playlists.size())
        startGenre({m_playlists.at(index).title, {}, {}, {}, {}, m_playlists.at(index).id});
}

void Backend::startGenre(Genre genre) {
    if (genre.title.isEmpty() || (genre.params.isEmpty() && genre.query.isEmpty() && genre.playlist.isEmpty()))
        return;
    // Like a playlist, the current track keeps playing until the genre's songs are ready.
    clearResults();
    reset();
    m_genre = genre;
    emit genreChanged();
    setStatus(tr("Loading %1…").arg(genre.title));
    if (!genre.playlist.isEmpty()) {
        m_genrePlaylists = {genre.playlist};
        fetchGenrePlaylist();
        return;
    }
    if (!genre.params.isEmpty())
        m_genreReply = m_network.post(musicRequest("browse"),
                                      musicBody({{"browseId", "FEmusic_moods_and_genres_category"}, {"params", genre.params}},
                                                "en", genre.region));
    else
        m_genreReply = m_network.post(musicRequest("search"), musicBody({{"query", genre.query}, {"params", kFeaturedPlaylists}}));
    connect(m_genreReply, &QNetworkReply::finished, this, &Backend::genrePageLoaded);
}

void Backend::genrePageLoaded() {
    QNetworkReply *reply = std::exchange(m_genreReply, nullptr);
    reply->deleteLater();
    const bool community = reply->property("community").toBool();
    if (reply->error() == QNetworkReply::NoError) {
        for (const QString &id : parseGenrePlaylists(reply->readAll()))
            if (!m_genrePlaylists.contains(id))
                m_genrePlaylists.append(id);
    } else if (m_genrePlaylists.isEmpty()) {
        m_resuming = false;
        setStatus({});
        setError(tr("Couldn't load %1: %2").arg(m_genre.title, reply->errorString()));
        return;
    }
    if (!m_genre.query.isEmpty() && !community && m_genrePlaylists.size() < kGenrePlaylists) {
        // A niche genre has few playlists of YouTube Music's own; its listeners' fill in.
        m_genreReply = m_network.post(musicRequest("search"), musicBody({{"query", m_genre.query}, {"params", kCommunityPlaylists}}));
        m_genreReply->setProperty("community", true);
        connect(m_genreReply, &QNetworkReply::finished, this, &Backend::genrePageLoaded);
        return;
    }
    // A genre's page lists its playlists in no particular order, a search by how well they match.
    if (m_genre.query.isEmpty())
        std::shuffle(m_genrePlaylists.begin(), m_genrePlaylists.end(), *QRandomGenerator::global());
    m_genrePlaylists = m_genrePlaylists.mid(0, kGenrePlaylists);
    fetchGenrePlaylist();
}

// The playlists are read one after another; YouTube Music's radio endpoint lists a playlist's songs too.
void Backend::fetchGenrePlaylist() {
    if (m_genrePlaylists.isEmpty()) {
        genreSeedsLoaded();
        return;
    }
    m_genreReply = m_network.post(musicRequest("next"),
                                  musicBody({{"playlistId", m_genrePlaylists.takeFirst()}, {"isAudioOnly", true}}));
    connect(m_genreReply, &QNetworkReply::finished, this, &Backend::genrePlaylistLoaded);
}

void Backend::genrePlaylistLoaded() {
    QNetworkReply *reply = std::exchange(m_genreReply, nullptr);
    reply->deleteLater();
    if (reply->error() == QNetworkReply::NoError) {
        m_genreSeeds += parseRadio(reply->readAll());
    } else if (m_genrePlaylists.isEmpty() && m_genreSeeds.isEmpty()) {
        // One playlist that won't load is skipped; all of them failing is worth saying.
        m_resuming = false;
        setStatus({});
        setError(tr("Couldn't load %1: %2").arg(m_genre.title, reply->errorString()));
        return;
    }
    fetchGenrePlaylist();
}

void Backend::genreSeedsLoaded() {
    // Curated playlists share their hits; each song leads the radio once.
    QList<Track> seeds;
    QSet<QString> keys;
    for (Track track : std::exchange(m_genreSeeds, {})) {
        if (keys.contains(songKey(track)))
            continue;
        keys.insert(songKey(track));
        track.fromPlaylist = true;
        seeds.append(track);
    }
    setStatus({});
    if (seeds.isEmpty()) {
        m_resuming = false;
        setError(tr("%1 has no playable tracks.").arg(m_genre.title));
        return;
    }
    setSeeds(seeds);
    if (!std::exchange(m_resuming, false))
        m_waiting = true;
    refill();
}

void Backend::playId(const QString &id) {
    playSong(Track{id});
}

void Backend::resume() {
    QSettings settings;
    const QStringList saved = settings.value("last/track").toStringList();
    if (saved.size() != 3 || saved.first().isEmpty())
        return;
    const Track track{saved.at(0), saved.at(1), saved.at(2), 0, settings.value("last/fromPlaylist").toBool()};
    const int position = settings.value("last/position").toInt();
    const QStringList savedGenre = settings.value("last/genre").toStringList();
    const Genre genre{savedGenre.value(0), savedGenre.value(1), {}, savedGenre.value(2), savedGenre.value(3), savedGenre.value(4)};
    const bool hasGenre = !genre.title.isEmpty() && !(genre.params.isEmpty() && genre.query.isEmpty() && genre.playlist.isEmpty());
    const bool chain = settings.value("last/chain", true).toBool();
    if (chain || (!hasGenre && m_playlistUrl.isEmpty())) {
        playSong(track);
    } else {
        // The track plays while the playlist or genre loads, whose songs then follow it instead of cutting in.
        if (hasGenre)
            startGenre(genre);
        else
            start(m_playlistUrl);
        m_resuming = true;
        m_seen.insert(songKey(track));
        m_queue.append(track);
        playNext();
    }
    m_resumeAt = position;
}

void Backend::playSong(const Track &song) {
    // Picking a song by hand takes back its dislike; nothing else undoes X.
    if (m_disliked.remove(song.id))
        QSettings().setValue("disliked", QStringList(m_disliked.cbegin(), m_disliked.cend()));
    clearResults();
    reset();
    setSeeds({song});
    m_chain = true;
    m_chainSeed = song;
    m_waiting = true;
    refill();
}

void Backend::start(const QString &input) {
    const QString url = input.trimmed();
    if (url.isEmpty())
        return;
    m_playlistUrl = url;
    QSettings().setValue("playlistUrl", url);
    emit playlistUrlChanged();

    // The current track keeps playing until the new playlist is ready.
    clearResults();
    reset();
    setStatus(tr("Loading playlist…"));
    m_loadingPlaylist = true;
    // "--" keeps a pasted link from ever being read as a yt-dlp option.
    m_fetch.start(m_ytdlp, {"--flat-playlist", "-J", "--no-warnings", "--", url});
}

void Backend::playlistLoaded(int code, QProcess::ExitStatus status) {
    if (!std::exchange(m_loadingPlaylist, false))
        return;
    const bool ok = code == 0 && status == QProcess::NormalExit;
    const auto seeds = ok ? parseEntries(m_fetch.readAllStandardOutput()) : QList<Track>{};
    if (seeds.isEmpty()) {
        setStatus({});
        setError(ok ? tr("That playlist has no playable tracks.")
                    : tr("Couldn't load the playlist: %1").arg(lastLine(m_fetch.readAllStandardError())));
        return;
    }
    setSeeds(seeds);
    setStatus(tr("%n tracks in playlist", "", int(seeds.size())));
    if (!std::exchange(m_resuming, false))
        m_waiting = true;
    refill();
}

void Backend::mixLoaded() {
    QNetworkReply *reply = std::exchange(m_mixReply, nullptr);
    reply->deleteLater();
    const auto mix = reply->error() == QNetworkReply::NoError ? parseRadio(reply->readAll()) : QList<Track>{};
    if (!mix.isEmpty()) {
        if (std::exchange(m_failures, 0) >= kMaxFailures)
            setError({});
        addRadio(m_mixSeed, mix);
        refill();
        return;
    }
    if (++m_failures >= kMaxFailures)
        setError(reply->error() != QNetworkReply::NoError
                     ? tr("Couldn't reach YouTube Music: %1").arg(reply->errorString())
                     : tr("YouTube Music returned no tracks."));
    // Offline, retrying at once fails at once; waiting rides out a Wi-Fi reconnect.
    QTimer::singleShot(std::min(m_failures, 6) * 5000, this, &Backend::refill);
}

void Backend::refill() {
    if (m_seeds.isEmpty() || m_mixReply || m_queue.size() >= kLowWater)
        return;
    const Track seed = m_chain ? m_chainSeed : nextSeed();
    fetchMix(seed);
    // A disliked playlist song still leads its mix, it just isn't played itself.
    if (!m_seen.contains(songKey(seed)) && !m_disliked.contains(seed.id)) {
        m_seen.insert(songKey(seed));
        m_queue.append(seed);
        queueChanged();
    }
}

void Backend::queueChanged() {
    emit upcomingChanged();
    if (m_waiting && !m_queue.isEmpty())
        playNext();
    else
        resolveNext();
}

void Backend::playNext() {
    if (m_queue.isEmpty()) {
        m_waiting = true;
        setStatus(tr("Finding the next track…"));
        refill();
        return;
    }
    m_waiting = false;
    // shortcut: a track that failed to play is remembered too, so P bounces off it; filter those if it gets in the way.
    if (!m_current.id.isEmpty() && !m_disliked.contains(m_current.id)) {
        m_history.append(m_current);
        if (m_history.size() > kHistory)
            m_history.removeFirst();
    }
    m_current = m_queue.takeFirst();
    m_resumeAt = 0;
    QSettings settings;
    settings.setValue("last/track", QStringList{m_current.id, m_current.title, m_current.artist});
    settings.setValue("last/fromPlaylist", m_current.fromPlaylist);
    settings.setValue("last/chain", m_chain);
    if (m_genre.title.isEmpty())
        settings.remove("last/genre");
    else
        settings.setValue("last/genre", QStringList{m_genre.title, m_genre.params, m_genre.query, m_genre.region, m_genre.playlist});
    settings.setValue("last/position", 0);
    loadCurrent();

    m_position = 0;
    m_duration = int(m_current.duration);
    setStatus({});
    emit currentChanged();
    emit positionChanged();
    emit durationChanged();
    emit playingChanged();
    emit upcomingChanged();
    refill();
    resolveNext();
}

void Backend::loadCurrent() {
    m_awaitingStream = false;
    const auto stream = m_streams.constFind(m_current.id);
    if (stream != m_streams.cend() && (stream->url.isEmpty() || !stream->expiry.hasExpired())) {
        // A resolved stream starts at once; a track yt-dlp failed on gets mpv's own try at its page.
        m_loadedStream = !stream->url.isEmpty();
        m_mpv.load(m_loadedStream ? stream->url : watchUrl(m_current.id));
        return;
    }
    // mpv would run a yt-dlp of its own on the watch page, as slow as ours and alongside it
    // when ours is already on this track, so the track waits for ours instead.
    m_streams.remove(m_current.id);
    m_awaitingStream = true;
    m_loadedStream = false;
    m_mpv.command({"stop"});
    m_mpv.command({"set_property", "pause", false});
    if (m_resolve.state() != QProcess::NotRunning && m_resolvingId != m_current.id) {
        m_resolveKilled = true;
        m_resolve.kill();
    }
}

void Backend::streamResolved(const QString &id, const QString &url) {
    // A failed track is kept too, or resolveNext would start yt-dlp for it again at once.
    if (!id.isEmpty())
        m_streams.insert(id, {url, QDeadlineTimer(kStreamLife)});
    if (m_awaitingStream && id == m_current.id)
        loadCurrent();
    resolveNext();
}

void Backend::resolveNext() {
    if (m_resolve.state() != QProcess::NotRunning)
        return;
    QString id;
    if (m_awaitingStream) {
        id = m_current.id;
    } else {
        // Until a watch URL plays, mpv's own yt-dlp is running; a second one at once doubles the peak memory.
        if (!m_current.id.isEmpty() && !m_loadedStream && m_position == 0)
            return;
        // Only links a skip or P can still reach are worth keeping.
        for (auto it = m_streams.begin(); it != m_streams.end();) {
            const auto reachable = [&](const Track &track) { return track.id == it.key(); };
            const bool keep = !it->expiry.hasExpired()
                && (it.key() == m_current.id || std::any_of(m_queue.cbegin(), m_queue.cend(), reachable)
                    || std::any_of(m_history.cbegin(), m_history.cend(), reachable));
            it = keep ? std::next(it) : m_streams.erase(it);
        }
        for (int i = 0; i < std::min(kPrefetch, int(m_queue.size())) && id.isEmpty(); ++i) {
            if (!m_streams.contains(m_queue.at(i).id))
                id = m_queue.at(i).id;
        }
        if (id.isEmpty())
            return;
    }
    m_resolvingId = id;
    m_resolve.start(m_ytdlp, {"-f", "bestaudio/best", "-g", "--no-playlist", "--no-warnings", "--", watchUrl(id)});
}

void Backend::trackEnded(bool failed) {
    if (failed && m_loadedStream) {
        // A resolved stream link expires after a few hours; try the page instead.
        m_loadedStream = false;
        m_streams.remove(m_current.id);
        m_mpv.load(watchUrl(m_current.id));
        return;
    }
    if (failed && ++m_playFailures >= kMaxFailures) {
        // Every track failing means yt-dlp or YouTube is broken; skipping on would never end.
        setError(tr("Couldn't play several tracks in a row. Press N to try again."));
        m_current = {};
        emit currentChanged();
        emit playingChanged();
        return;
    }
    if (failed)
        setError(tr("Couldn't play “%1”, skipped it.").arg(m_current.title), true);
    playNext();
}

void Backend::togglePause() {
    if (!m_current.id.isEmpty())
        m_mpv.command({"set_property", "pause", !m_paused});
    else if (!m_seeds.isEmpty())
        playNext();
    else if (!m_genre.title.isEmpty()) {
        // The genre's songs failed to load; Play tries again.
        if (!m_genreReply)
            startGenre(m_genre);
    } else if (!m_playlistUrl.isEmpty() && !m_loadingPlaylist)
        start(m_playlistUrl);
}

void Backend::next() {
    m_failures = 0;
    m_playFailures = 0;
    setError({});
    if (!m_seeds.isEmpty())
        playNext();
}

void Backend::previous() {
    if (m_history.isEmpty())
        return;
    // The track being left comes back right after the one before it.
    if (!m_current.id.isEmpty())
        m_queue.prepend(std::exchange(m_current, {}));
    m_queue.prepend(m_history.takeLast());
    playNext();
}

void Backend::dislike() {
    if (m_current.id.isEmpty())
        return;
    m_disliked.insert(m_current.id);
    QSettings().setValue("disliked", QStringList(m_disliked.cbegin(), m_disliked.cend()));
    next();
}

void Backend::fetchMix(const Track &seed) {
    m_mixSeed = seed;
    m_mixReply = m_network.post(musicRequest("next"),
                                musicBody({{"videoId", seed.id}, {"playlistId", "RDAMVM" + seed.id}, {"isAudioOnly", true}}));
    connect(m_mixReply, &QNetworkReply::finished, this, &Backend::mixLoaded);
}

void Backend::abortMix() {
    drop(m_mixReply, this);
}

void Backend::playQueued(int index) {
    if (index < 0 || index >= m_queue.size())
        return;
    const Track track = m_queue.takeAt(index);
    // The tracks it replaces were never heard, so other mixes may bring them back.
    for (const auto &dropped : std::as_const(m_queue))
        m_seen.remove(songKey(dropped));
    m_queue = {track};
    // Its own mix comes next; a playlist's seeds take over after it, a song's radio goes on from it.
    abortMix();
    fetchMix(track);
    if (m_chain)
        m_chainSeed = track;
    next();
}

void Backend::seek(int seconds) {
    if (!m_current.id.isEmpty())
        m_mpv.command({"seek", seconds, "relative"});
}

void Backend::seekTo(int seconds) {
    // A track still waiting for its stream has nothing to seek in yet; it starts there instead.
    if (m_awaitingStream)
        m_resumeAt = seconds;
    else if (!m_current.id.isEmpty())
        m_mpv.command({"seek", seconds, "absolute"});
}

void Backend::changeVolume(int delta) { setVolume(m_volume + delta); }

void Backend::setVolume(int target) {
    const int volume = std::clamp(target, 0, 100);
    if (volume == m_volume)
        return;
    m_volume = volume;
    m_mpv.command({"set_property", "volume", m_volume});
    QSettings().setValue("volume", m_volume);
    emit volumeChanged();
}

void Backend::setNormalize(bool normalize) {
    if (normalize == m_normalize)
        return;
    m_normalize = normalize;
    m_mpv.command({"set_property", "af", m_normalize ? kNormalize : ""});
    QSettings().setValue("normalize", m_normalize);
    emit normalizeChanged();
}

void Backend::setStatus(const QString &status) {
    if (status == m_status)
        return;
    m_status = status;
    emit statusChanged();
}

void Backend::setError(const QString &error, bool clearsOnPlay) {
    m_errorClearsOnPlay = clearsOnPlay;
    if (error == m_error)
        return;
    m_error = error;
    emit errorChanged();
}
