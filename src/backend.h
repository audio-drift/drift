#pragma once

#include <QDeadlineTimer>
#include <QHash>
#include <QNetworkAccessManager>
#include <QNetworkReply>
#include <QObject>
#include <QPointer>
#include <QProcess>
#include <QSet>
#include <QVariant>

#include "mpv.h"

struct Track {
    QString id;
    QString title;
    QString artist;
    double duration = 0;
    bool fromPlaylist = false;

    QVariantMap toMap() const;
};

// A mood or genre: one from YouTube Music's "Moods & genres", or any other found by searching for its playlists.
struct Genre {
    QString title;
    QString params; // opens its page of curated playlists in "Moods & genres"
    QString section; // "Moods & moments" or "Genres", in YouTube Music's words
    QString query; // or: searched for, its playlists found that way
    QString region; // the country whose catalog listed it ("gl"); empty for the one YouTube Music picks
    QString playlist; // or: one playlist picked from a search, its id
};

// A playlist found by searching, as the window lists it.
struct Playlist {
    QString id;
    QString title;
    QString details; // "Phonk Wave • 1.2M views"
};

// Endless radio from a playlist: each song from the playlist takes a turn as
// the seed, followed by a few tracks from YouTube's own radio mix for it, so
// the stream stays close to the playlist's taste and never runs out.
class Backend : public QObject {
    Q_OBJECT
    Q_PROPERTY(QString playlistUrl READ playlistUrl NOTIFY playlistUrlChanged)
    Q_PROPERTY(QString status READ status NOTIFY statusChanged)
    Q_PROPERTY(QString error READ error NOTIFY errorChanged)
    Q_PROPERTY(bool playing READ playing NOTIFY playingChanged)
    Q_PROPERTY(QVariantMap current READ current NOTIFY currentChanged)
    Q_PROPERTY(QVariantList upcoming READ upcoming NOTIFY upcomingChanged)
    Q_PROPERTY(QVariantList results READ results NOTIFY resultsChanged)
    Q_PROPERTY(int position READ position NOTIFY positionChanged)
    Q_PROPERTY(int duration READ duration NOTIFY durationChanged)
    Q_PROPERTY(int volume READ volume NOTIFY volumeChanged)
    Q_PROPERTY(bool normalize READ normalize WRITE setNormalize NOTIFY normalizeChanged)
    Q_PROPERTY(QVariantList genres READ genres NOTIFY genresChanged)
    Q_PROPERTY(bool loadingGenres READ loadingGenres NOTIFY genresChanged)
    Q_PROPERTY(QString query READ query NOTIFY resultsChanged)
    Q_PROPERTY(QVariantList playlists READ playlists NOTIFY resultsChanged)
    Q_PROPERTY(QString genre READ genre NOTIFY genreChanged)

public:
    explicit Backend(const QString &ytdlp = "yt-dlp", const QString &mpv = "mpv", QObject *parent = nullptr);
    ~Backend() override;

    QString playlistUrl() const { return m_playlistUrl; }
    QString status() const { return m_status; }
    QString error() const { return m_error; }
    bool playing() const { return !m_current.id.isEmpty() && !m_paused; }
    QVariantMap current() const { return m_current.toMap(); }
    QVariantList upcoming() const;
    QVariantList results() const;
    // The playlists the search found alongside its songs.
    QVariantList playlists() const;
    int position() const { return m_position; }
    int duration() const { return m_duration; }
    int volume() const { return m_volume; }
    bool normalize() const { return m_normalize; }
    // Evens out the loudness between tracks, which YouTube leaves to its own player.
    void setNormalize(bool normalize);
    bool hasPrevious() const { return !m_history.isEmpty(); }
    // The catalog's sections and Drift's own last, each {title, genres: [{title, index}]}, index being playGenre's.
    QVariantList genres() const;
    bool loadingGenres() const { return m_genresReply; }
    // The search the results are for.
    QString query() const { return m_query; }
    // The mood or genre the radio plays, empty for a playlist or a song.
    QString genre() const { return m_genre.title; }
    // The language YouTube Music names the moods and genres in.
    void setLanguage(const QString &language);

    // A playlist link starts its radio; anything else searches for songs.
    Q_INVOKABLE void submit(const QString &text);
    Q_INVOKABLE void start(const QString &url);
    Q_INVOKABLE void search(const QString &query);
    Q_INVOKABLE void clearResults();
    // Endless radio of songs like this search result.
    Q_INVOKABLE void playSimilar(int index);
    // Fetches the moods and genres once, from the catalogs of the user's region and kRegions;
    // the window asks when it first shows them.
    Q_INVOKABLE void loadGenres();
    // Any genre at all, as a search for its playlists: "phonk", "city pop".
    Q_INVOKABLE void playQuery(const QString &query);
    // Radio from one playlist the search found: its songs lead, as a genre's do.
    Q_INVOKABLE void playPlaylist(int index);
    // Endless radio of a mood or genre: songs from its curated playlists lead, a few from their mixes follow.
    Q_INVOKABLE void playGenre(int index);
    // By value: a retry passes the genre playing, which starting over clears.
    void startGenre(Genre genre);
    // The same radio for a track known only by its id, as a drift:// link gives it.
    void playId(const QString &id);
    // Plays the track the last run ended on, from where it stopped, and its radio after it.
    void resume();
    Q_INVOKABLE void togglePause();
    Q_INVOKABLE void next();
    Q_INVOKABLE void previous();
    // Skips the current track and keeps it out of every radio from now on.
    Q_INVOKABLE void dislike();
    // Plays this track from Up next now and rebuilds Up next from its radio.
    Q_INVOKABLE void playQueued(int index);
    Q_INVOKABLE void seek(int seconds);
    Q_INVOKABLE void seekTo(int seconds);
    Q_INVOKABLE void changeVolume(int delta);
    void setVolume(int volume);

    // The radio's queue, public so tests can drive it without the network.
    static QList<Track> parseEntries(const QByteArray &json);
    static QList<Track> parseRadio(const QByteArray &json);
    static QList<Track> parseSearch(const QByteArray &json);
    static QList<Genre> parseGenres(const QByteArray &json);
    // The playlists on a mood or genre's page, or in a search for playlists.
    static QList<Playlist> parsePlaylists(const QByteArray &json);
    static QStringList parseGenrePlaylists(const QByteArray &json);
    // Adds another region's genres to a catalog, each into its own section, skipping the ones it has.
    static void mergeGenres(QList<Genre> &catalog, const QList<Genre> &genres, const QString &region);
    Q_INVOKABLE static bool isLink(const QString &text);
    static QString songKey(const Track &track);
    // The video id in a drift://play/<id> link, or nothing for anything else.
    static QString linkId(const QString &link);
    void setSeeds(const QList<Track> &seeds);
    Track nextSeed();
    void addRadio(const Track &seed, const QList<Track> &mix);
    QList<Track> queue() const { return m_queue; }

signals:
    void playlistUrlChanged();
    void statusChanged();
    void errorChanged();
    void playingChanged();
    void currentChanged();
    void upcomingChanged();
    void resultsChanged();
    void positionChanged();
    void durationChanged();
    void volumeChanged();
    void normalizeChanged();
    void genresChanged();
    void genreChanged();

private:
    void playlistLoaded(int code, QProcess::ExitStatus status);
    void mixLoaded();
    void playSong(const Track &song);
    void reset();
    void refill();
    void fetchMix(const Track &seed);
    void fetchCatalog();
    void genrePageLoaded();
    void fetchGenrePlaylist();
    void genrePlaylistLoaded();
    void genreSeedsLoaded();
    void abortMix();
    void queueChanged();
    void playNext();
    void loadCurrent();
    void resolveNext();
    void streamResolved(const QString &id, const QString &url);
    void trackEnded(bool failed);
    void setStatus(const QString &status);
    void setError(const QString &error, bool clearsOnPlay = false);

    QString m_ytdlp;
    Mpv m_mpv;
    QProcess m_fetch;
    bool m_loadingPlaylist = false;
    QNetworkAccessManager m_network;
    QPointer<QNetworkReply> m_mixReply, m_searchReply, m_playlistSearchReply, m_genresReply, m_genreReply;
    QList<Genre> m_genres;
    // Regions whose catalogs are still to load, and the genres loaded so far.
    QStringList m_catalogRegions;
    QList<Genre> m_catalog;
    QString m_query;
    QString m_language;
    // The mood or genre playing, its playlists still to read and the songs read so far.
    Genre m_genre;
    QStringList m_genrePlaylists;
    QList<Track> m_genreSeeds;
    QList<Track> m_results;
    QList<Playlist> m_playlists;
    QProcess m_resolve;
    QString m_resolvingId;
    // Set when the process is killed for a track that's wanted sooner; its result means nothing.
    bool m_resolveKilled = false;
    struct Stream {
        QString url; // empty: yt-dlp failed, mpv tries the watch page itself
        QDeadlineTimer expiry;
    };
    // Stream links resolved ahead of time, for the next tracks, the current one and those P goes back to.
    QHash<QString, Stream> m_streams;
    // The current track waits for m_resolve instead of starting mpv's own yt-dlp.
    bool m_awaitingStream = false;

    QString m_playlistUrl, m_status, m_error;
    bool m_errorClearsOnPlay = false;
    QList<Track> m_seeds;
    QList<int> m_seedOrder;
    int m_seedCursor = 0, m_cycle = -1, m_failures = 0, m_playFailures = 0, m_emptyMixes = 0;
    Track m_mixSeed;
    // A song's radio has a single seed and follows the mixes from it.
    bool m_chain = false;
    Track m_chainSeed;
    QList<Track> m_queue;
    QSet<QString> m_seen;
    // Video ids, not song keys: a key is only a title, too wide a net to ban for good.
    QSet<QString> m_disliked;
    Track m_current;
    QList<Track> m_history;
    bool m_waiting = false, m_paused = false, m_loadedStream = false, m_resuming = false, m_normalize = true;
    int m_position = 0, m_duration = 0, m_volume = 80, m_resumeAt = 0;
};
