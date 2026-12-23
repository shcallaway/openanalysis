-- Hand-written Mixxx library for the converter smoke run (schema version 39).
-- Audio lives in vectors/; the smoke script points @ROOT@ at this checkout.
-- Loaded with Python's sqlite3 module: no Mixxx install and no real library involved.
-- Cases: BeatGrid-2.0, legacy BeatGrid-1.0, BeatMap-1.0 with a tempo change, a track with
-- only a cached bpm, hot cues, a saved loop, an Intro cue and a black cue at 0, crates,
-- a playlist, Auto DJ and history playlists, a track removed in Mixxx, a track whose
-- audio is gone, and values that are not canonical (track number 01, a year with a day).

CREATE TABLE settings (name TEXT UNIQUE NOT NULL, value TEXT, locked INTEGER DEFAULT 0, hidden INTEGER DEFAULT 0);
CREATE TABLE track_locations (
  id INTEGER PRIMARY KEY AUTOINCREMENT, location varchar(512) UNIQUE, filename varchar(512),
  directory varchar(512), filesize INTEGER, fs_deleted INTEGER, needs_verification INTEGER);
CREATE TABLE library (
  id INTEGER PRIMARY KEY AUTOINCREMENT, artist varchar(64), title varchar(64), album varchar(64),
  year varchar(16), genre varchar(64), tracknumber varchar(3),
  location INTEGER REFERENCES track_locations(location), comment varchar(256), url varchar(256),
  duration FLOAT, bitrate INTEGER, samplerate INTEGER, cuepoint INTEGER, bpm FLOAT,
  wavesummaryhex BLOB, channels INTEGER, datetime_added DEFAULT CURRENT_TIMESTAMP,
  mixxx_deleted INTEGER, played INTEGER, header_parsed INTEGER DEFAULT 0,
  filetype varchar(8) DEFAULT '?', replaygain FLOAT DEFAULT 0, timesplayed INTEGER DEFAULT 0,
  rating INTEGER DEFAULT 0, key varchar(8) DEFAULT '', beats BLOB, beats_version TEXT,
  composer varchar(64) DEFAULT '', bpm_lock INTEGER DEFAULT 0, beats_sub_version TEXT DEFAULT '',
  keys BLOB, keys_version TEXT, keys_sub_version TEXT, key_id INTEGER DEFAULT 0,
  grouping TEXT DEFAULT '', album_artist TEXT DEFAULT '', coverart_source INTEGER DEFAULT 0,
  coverart_type INTEGER DEFAULT 0, coverart_location TEXT DEFAULT '', coverart_hash INTEGER DEFAULT 0,
  replaygain_peak REAL DEFAULT -1.0, tracktotal TEXT DEFAULT '//', color INTEGER,
  coverart_color INTEGER, coverart_digest BLOB, last_played_at DATETIME DEFAULT NULL,
  source_synchronized_ms INTEGER DEFAULT NULL);
CREATE TABLE Playlists (
  id INTEGER PRIMARY KEY, name varchar(48), position INTEGER, hidden INTEGER DEFAULT 0 NOT NULL,
  date_created datetime, date_modified datetime, locked INTEGER DEFAULT 0);
CREATE TABLE PlaylistTracks (
  id INTEGER PRIMARY KEY, playlist_id INTEGER REFERENCES Playlists(id),
  track_id INTEGER REFERENCES library(id), position INTEGER, pl_datetime_added);
CREATE TABLE cues (
  id INTEGER PRIMARY KEY AUTOINCREMENT, track_id INTEGER NOT NULL REFERENCES library(id),
  type INTEGER DEFAULT 0 NOT NULL, position INTEGER DEFAULT -1 NOT NULL,
  length INTEGER DEFAULT 0 NOT NULL, hotcue INTEGER DEFAULT -1 NOT NULL,
  label TEXT DEFAULT '' NOT NULL, color INTEGER DEFAULT 4294901760 NOT NULL);
CREATE TABLE crates (
  id INTEGER PRIMARY KEY AUTOINCREMENT, name varchar(48) UNIQUE NOT NULL, count INTEGER DEFAULT 0,
  show INTEGER DEFAULT 1, locked INTEGER DEFAULT 0, autodj_source INTEGER DEFAULT 0);
CREATE TABLE crate_tracks (
  crate_id INTEGER NOT NULL REFERENCES crates(id), track_id INTEGER NOT NULL REFERENCES library(id),
  UNIQUE (crate_id, track_id));

INSERT INTO settings (name, value) VALUES ('mixxx.schema.version','39'),('mixxx.schema.last_used_version','39'),('mixxx.schema.min_compatible_version','3');
INSERT INTO track_locations VALUES (1,'@ROOT@/vectors/click-44k.flac','click-44k.flac','@ROOT@/vectors',11263,0,0);
INSERT INTO track_locations VALUES (2,'@ROOT@/vectors/click-lame-header.mp3','click-lame-header.mp3','@ROOT@/vectors',49527,0,0);
INSERT INTO track_locations VALUES (3,'@ROOT@/vectors/click-no-header.mp3','click-no-header.mp3','@ROOT@/vectors',48901,0,0);
INSERT INTO track_locations VALUES (4,'@ROOT@/vectors/click-aac-apple.m4a','click-aac-apple.m4a','@ROOT@/vectors',5082,0,0);
INSERT INTO track_locations VALUES (5,'@ROOT@/vectors/click-44k.wav','click-44k.wav','@ROOT@/vectors',352844,0,0);
INSERT INTO track_locations VALUES (6,'/nonexistent/Music/gone.mp3','gone.mp3','/nonexistent/Music',0,1,0);
INSERT INTO track_locations VALUES (7,'@ROOT@/vectors/click-48k.opus','click-48k.opus','@ROOT@/vectors',3902,0,0);
INSERT INTO library (id, location, mixxx_deleted, header_parsed, artist, title, album, album_artist, year, genre, tracknumber, tracktotal, comment, rating, timesplayed, color, samplerate, channels, duration, bitrate, bpm, bpm_lock, key, key_id, composer, grouping, url, filetype, replaygain, replaygain_peak, played, datetime_added, last_played_at, cuepoint, beats, beats_version, beats_sub_version, keys, keys_version, keys_sub_version, coverart_source, coverart_type, coverart_location, coverart_hash, coverart_color) VALUES (1, 1, 0, 1, 'Example Artist', 'Steady & Bright', 'Fixture Album', 'Example Artist', '2024', 'House', '3', '12', 'hand-written', 4, 7, 16711807, 44100, 2, 2.0, 900, 124.0, 1, 'Am', 22, 'C. Poser', 'Warm', 'https://example.com', 'flac', -6.5, 0.97, 1, '2026-12-01 10:20:30', '2026-12-20 21:00:00', 4410.0, X'0a09090000000000005f401203089d11', 'BeatGrid-2.0', '', X'08161202416d2002', 'KeyMap-1.0', '', 2, 1, 'cover.jpg', 12345, 255);
INSERT INTO library (id, location, mixxx_deleted, header_parsed, artist, title, year, genre, tracknumber, tracktotal, samplerate, channels, bpm, key_id, key, datetime_added, beats, beats_version, beats_sub_version, keys_version) VALUES (2, 2, 0, 1, 'Example Artist', 'Meter Change', '2024-06-07', 'Techno', '01', '', 44100, 2, 100.0, 0, '', '2026-12-02T08:00:00.250Z', X'0a03089d110a0408bfbd010a0408e1e9020a04088396040a0408dbfb050a0408b3e107', 'BeatMap-1.0', 'rounding=V4', 'KeyMap-1.0');
INSERT INTO library (id, location, mixxx_deleted, header_parsed, artist, title, samplerate, channels, bpm, key_id, key, datetime_added, timesplayed) VALUES (3, 3, 0, 1, 'Other Artist', 'No Header', 44100, 2, 128.0, 1, 'C', '2026-12-03 00:00:00', 0);
INSERT INTO library (id, location, mixxx_deleted, header_parsed, artist, title, samplerate, channels, bpm, beats, beats_version, year, tracknumber, tracktotal, datetime_added, rating) VALUES (4, 4, 0, 1, 'Other Artist', 'Apple AAC', 44100, 2, 100.0, X'000000000000594000000000003aa140', 'BeatGrid-1.0', 'soon', 'x', 'y', '2026-12-04 12:00:00', 9);
INSERT INTO library (id, location, mixxx_deleted, header_parsed, artist, title, samplerate, datetime_added) VALUES (5, 5, 1, 1, 'Gone Artist', 'Removed In Mixxx', 44100, '2026-12-05 00:00:00');
INSERT INTO library (id, location, mixxx_deleted, header_parsed, artist, title, samplerate, datetime_added) VALUES (6, 6, 0, 1, 'Missing Artist', 'Audio Is Gone', 44100, '2026-12-06 00:00:00');
INSERT INTO library (id, location, mixxx_deleted, header_parsed, artist, title, samplerate, channels, datetime_added, genre) VALUES (7, 7, 0, 1, 'Opus Artist', 'Opus Click', 48000, 2, '2026-12-07 00:00:00', 'Ambient');
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (1,2,4410.0,0,-1,'',16747520);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (1,1,88200.0,0,0,'Drop',16711680);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (1,1,176400.0,0,1,'',3169023);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (1,4,264600.0,44100.0,2,'Loop A',255);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (1,4,352800.0,88200.0,-1,'Saved loop',15921919);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (1,6,8820.0,88200.0,-1,'',255);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (1,1,0.0,0,5,'',0);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (2,1,4410.0,0,0,'First',16747520);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (3,1,5468.5,0,0,'Intro',65280);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (4,1,8820.0,0,3,'',255);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color) VALUES (7,1,9600.0,0,0,'',16747520);
INSERT INTO Playlists (id, name, position, hidden, date_created, date_modified, locked) VALUES (1,'Warm-up',1,0,'2026-12-01 09:00:00','2026-12-01 09:30:00',1);
INSERT INTO Playlists (id, name, position, hidden, date_created, date_modified, locked) VALUES (2,'Auto DJ',2,1,'2026-12-01 09:00:00','2026-12-01 09:30:00',0);
INSERT INTO Playlists (id, name, position, hidden, date_created, date_modified, locked) VALUES (3,'2026-12-01',3,2,'2026-12-01 09:00:00','2026-12-01 09:30:00',0);
INSERT INTO PlaylistTracks (id, playlist_id, track_id, position) VALUES (1,1,3,1);
INSERT INTO PlaylistTracks (id, playlist_id, track_id, position) VALUES (2,1,1,2);
INSERT INTO PlaylistTracks (id, playlist_id, track_id, position) VALUES (3,1,2,3);
INSERT INTO PlaylistTracks (id, playlist_id, track_id, position) VALUES (4,1,5,4);
INSERT INTO PlaylistTracks (id, playlist_id, track_id, position) VALUES (5,2,3,1);
INSERT INTO PlaylistTracks (id, playlist_id, track_id, position) VALUES (6,3,1,1);
INSERT INTO crates (id, name, count, show, locked, autodj_source) VALUES (1,'House',2,1,0,0),(2,'Peak time',1,1,1,1);
INSERT INTO crate_tracks (crate_id, track_id) VALUES (1,1),(1,2),(2,3),(2,6);
