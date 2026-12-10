#!/usr/bin/env python3
"""A fake Calibre (server side of the smart device protocol) for tests.

Derived from calibre's src/calibre/devices/smart_device_app/driver.py
(https://github.com/kovidgoyal/calibre): the framing (_read_string_from_net,
_send_byte_string, _call_client), the handshake in open(), books(),
upload_books()/_put_file(), sync_booklists(), delete_books(), get_file(),
synchronize_with_db()'s read-sync rules and the UDP broadcast responder in
ConnectionListener.run() are translated or adapted from that file, with the
same names and, for the framing, the same code.
calibre is Copyright (C) Kovid Goyal and calibre contributors (driver.py: Charles
Haley); licensed GPL-3.0 (calibre's LICENSE; the file carries no header of its
own). Incorporated into this AGPL-3.0-or-later work under GPL-3.0 section 13.

usage: fake_calibre.py [options] UDP_PORT...
  --password PW           require this password (like the driver's option)
  --expect-bad-password   exit 0 iff the device fails the password check
  --seeded LPATH          a book (with calibre metadata) already on the device
  --raw LPATH             a book on the device without calibre metadata
  --read-col/--date-col   sync column names (defaults #read / #read_date)
Prints "READY <udp_port> <tcp_port>" once listening. Exit 0 only if all checks
passed; failures are printed as "FAIL: ...".
"""
import argparse
import base64
import datetime
import hashlib
import json
import select
import socket
import sys
import threading
import time

ZEROCONF_CLIENT_STRING = 'calibre wireless device client'
OP = {
    'NOOP': 12, 'OK': 0, 'BOOK_DONE': 11, 'CALIBRE_BUSY': 18, 'SET_LIBRARY_INFO': 19,
    'DELETE_BOOK': 13, 'DISPLAY_MESSAGE': 17, 'ERROR': 20, 'FREE_SPACE': 5,
    'GET_BOOK_FILE_SEGMENT': 14, 'GET_BOOK_METADATA': 15, 'GET_BOOK_COUNT': 6,
    'GET_DEVICE_INFORMATION': 3, 'GET_INITIALIZATION_INFO': 9, 'SEND_BOOKLISTS': 7,
    'SEND_BOOK': 8, 'SEND_BOOK_METADATA': 16, 'SET_CALIBRE_DEVICE_INFO': 1,
    'SET_CALIBRE_DEVICE_NAME': 2, 'TOTAL_SPACE': 4, 'GET_COLLECTIONS': 21,
    'UPDATE_COLLECTIONS': 22,
}
REV = {v: k for k, v in OP.items()}
MESSAGE_PASSWORD_ERROR, MESSAGE_UPDATE_NEEDED, MESSAGE_SHOW_TOAST = 1, 2, 3
CURRENT_CC_VERSION = 128

failures = []


def check(cond, msg):
    if not cond:
        failures.append(msg)
        print('FAIL:', msg, flush=True)
    return cond


def iso(dt=None):
    return (dt or datetime.datetime.now(datetime.timezone.utc)).isoformat()


class Fatal(Exception):
    pass


class Calibre:
    """The bits of SMART_DEVICE_APP we need, same wire behaviour."""

    def __init__(self, sock, opts):
        self.sock = sock
        self.opts = opts
        self.cache = {}  # device_book_cache: uuid+lpath -> metadata (dict)
        self.known = {}  # known_metadata: lpath -> metadata
        self.db = {}     # calibre's database view: lpath -> {col: value} changed by sync
        self.library = 'Fake Library'

    # ---- framing: copied from the driver -----------------------------------
    def _read_binary_from_net(self, length):
        return self.sock.recv(length)

    def _read_string_from_net(self):
        data = b'0'
        while True:
            dex = data.find(b'[')
            if dex >= 0:
                break
            v = self._read_binary_from_net(2)
            if len(v) == 0:
                return b''
            data += v
        total_len = int(data[:dex])
        data = data[dex:]
        pos = len(data)
        while pos < total_len:
            v = self._read_binary_from_net(total_len - pos)
            if len(v) == 0:
                return b''
            data += v
            pos += len(v)
        return data

    def _send_byte_string(self, s):
        self.sock.sendall(s)

    def call_client(self, op, arg, wait_for_response=True):
        s = json.dumps([OP[op], arg])
        self._send_byte_string((b'%d' % len(s)) + s.encode('utf-8'))
        if not wait_for_response:
            return None, None
        return self.receive()

    def receive(self):
        v = self._read_string_from_net()
        if not v:
            raise Fatal('protocol error -- empty json string (device closed?)')
        v = json.loads(v)
        return (REV[v[0]], v[1])

    # ---- open() --------------------------------------------------------------
    def open(self):
        o = self.opts
        if o.password:
            challenge = iso()
            h = hashlib.sha1()
            h.update(o.password.encode('UTF-8'))
            h.update(challenge.encode('UTF-8'))
            digest = h.hexdigest()
        else:
            challenge, digest = '', ''
        opcode, info = self.call_client('GET_INITIALIZATION_INFO', {
            'serverProtocolVersion': 1,
            'validExtensions': ['epub', 'pdf', 'mobi', 'txt', 'fb2'],
            'passwordChallenge': challenge,
            'currentLibraryName': self.library,
            'currentLibraryUUID': 'lib-uuid-1',
            'pubdateFormat': 'MMM yyyy', 'timestampFormat': 'dd MMM yyyy',
            'lastModifiedFormat': 'dd MMM yyyy',
            'calibre_version': [8, 0, 0],
            'canSupportUpdateBooks': True, 'canSupportLpathChanges': True,
        })
        if not check(opcode == 'OK', 'init: opcode not OK: %r' % opcode):
            raise Fatal('init')
        check(info.get('versionOK', False) is True, 'init: versionOK')
        check(info.get('maxBookContentPacketLen', 0) > 0, 'init: maxBookContentPacketLen')
        for k in ('canStreamBooks', 'canStreamMetadata', 'canReceiveBookBinary', 'canDeleteMultipleBooks'):
            check(info.get(k, False) is True, 'init: %s must be true' % k)
        self.can_cache = info.get('canUseCachedMetadata', False)
        self.cache_uses_lpaths = info.get('cacheUsesLpaths', False)
        check(self.cache_uses_lpaths is True, 'init: cacheUsesLpaths')
        self.can_send_ok = info.get('canSendOkToSendbook', False)
        check(self.can_send_ok is True, 'init: canSendOkToSendbook')
        check(info.get('canAcceptLibraryInfo', False) is True, 'init: canAcceptLibraryInfo')
        check(isinstance(info.get('deviceKind', ''), str) and info.get('deviceKind'), 'init: deviceKind')
        check(isinstance(info.get('deviceName'), str) and info.get('deviceName'), 'init: deviceName')
        app = info.get('appName', '')
        ver = info.get('ccVersionNumber', '0')
        check(not (app == 'CalibreCompanion' and isinstance(ver, (int, float)) and ver < CURRENT_CC_VERSION),
              'init: client would be told to update')
        self.max_packet = info.get('maxBookContentPacketLen', 4096)
        exts = info.get('acceptedExtensions')
        if not check(isinstance(exts, list) and len(exts) > 0, 'init: acceptedExtensions'):
            raise Fatal('init')
        self.exts = exts
        check(isinstance(info.get('extensionPathLengths', {}), dict), 'init: extensionPathLengths')
        check(isinstance(info.get('coverHeight', 0), int), 'init: coverHeight')
        self.read_col = info.get('isReadSyncCol')
        self.date_col = info.get('isReadDateSyncCol')
        check(self.read_col == o.read_col, 'init: isReadSyncCol %r' % (self.read_col,))
        check(self.date_col == o.date_col, 'init: isReadDateSyncCol %r' % (self.date_col,))
        if o.password:
            rh = info.get('passwordHash')
            if rh is None:
                raise Fatal('missing password hash')
            if rh != digest:
                try:
                    self.call_client('DISPLAY_MESSAGE', {
                        'messageKind': MESSAGE_PASSWORD_ERROR,
                        'currentLibraryName': self.library, 'currentLibraryUUID': 'lib-uuid-1'})
                except Exception:
                    pass
                self.sock.close()
                if o.expect_bad_password:
                    print('password mismatch, as expected', flush=True)
                    sys.exit(0)
                raise Fatal('password mismatch')
        elif info.get('passwordHash', '') not in ('', None):
            check(False, 'init: unexpected passwordHash without a password')
        if o.expect_bad_password:
            check(False, 'expected the password check to fail')

    # ---- simple queries --------------------------------------------------------
    def device_information(self):
        opcode, result = self.call_client('GET_DEVICE_INFORMATION', {})
        check(opcode == 'OK', 'GET_DEVICE_INFORMATION opcode')
        di = result['device_info']
        check(isinstance(di.get('device_store_uuid'), str) and di['device_store_uuid'], 'device_store_uuid')
        check('version' in result and 'device_version' in result, 'version fields')
        return di

    def total_free(self):
        opcode, r = self.call_client('TOTAL_SPACE', {})
        check(opcode == 'OK' and isinstance(r.get('total_space_on_device'), int), 'TOTAL_SPACE')
        opcode, f = self.call_client('FREE_SPACE', {})
        check(opcode == 'OK' and isinstance(f.get('free_space_on_device'), int), 'FREE_SPACE')
        check(f['free_space_on_device'] <= r['total_space_on_device'], 'free <= total')
        check(r['total_space_on_device'] > 0, 'total > 0')

    # ---- books() -----------------------------------------------------------------
    def get_file(self, lpath):
        opcode, result = self.call_client('GET_BOOK_FILE_SEGMENT', {
            'lpath': lpath, 'position': 0, 'thisBook': 0, 'totalBooks': 1,
            'canStream': True, 'canStreamBinary': True})
        if opcode != 'OK':
            raise Fatal('request for book data failed: %r %r' % (opcode, result))
        remaining = result['fileLength']
        out = b''
        while remaining > 0:
            v = self._read_binary_from_net(min(remaining, self.max_packet))
            if not v:
                raise Fatal('short file')
            out += v
            remaining -= len(v)
        return out

    def books(self, use_cache=True):
        """Returns {lpath: book dict}; also runs the read-sync rules."""
        will_cache = self.can_cache and use_cache
        opcode, result = self.call_client('GET_BOOK_COUNT', {
            'canStream': True, 'canScan': True, 'willUseCachedMetadata': will_cache,
            'supportsSync': bool(self.read_col) or bool(self.date_col),
            'canSupportBookFormatSync': True})
        if not check(opcode == 'OK', 'GET_BOOK_COUNT opcode'):
            raise Fatal('count')
        count = result['count']
        check(result.get('willStream') is True and result.get('willScan') is True, 'GET_BOOK_COUNT willStream/willScan')
        books = {}
        stats = {'from_cache': 0, 'fetched': 0}
        if will_cache:
            brief = []
            for _ in range(count):
                opcode, r = self.receive()
                check(opcode == 'OK', 'brief record opcode')
                for k in ('priKey', 'uuid', 'lpath', 'last_modified', 'extension'):
                    check(k in r, 'brief record lacks %s' % k)
                brief.append(r)
            to_send = []
            for r in brief:
                key = (r['uuid'] or '') + r['lpath'] if r.get('uuid') else None
                cached = self.cache.get(key) if key else None
                if cached is not None and cached.get('last_modified') == r['last_modified']:
                    book = dict(cached)
                    book.update({k: r.get(k) for k in ('_is_read_', '_sync_type_', '_last_read_date_')})
                    books[book['lpath']] = book
                    stats['from_cache'] += 1
                else:
                    to_send.append(r['priKey'])
            count = len(to_send)
            self.call_client('NOOP', {'count': count}, wait_for_response=False)
            for pk in to_send:
                self.call_client('NOOP', {'priKey': pk}, wait_for_response=False)
        for _ in range(count):
            opcode, r = self.receive()
            if not check(opcode == 'OK', 'book metadata opcode'):
                raise Fatal('book metadata not returned')
            r.pop('_series_sort_', None)
            check('lpath' in r and 'title' in r and 'authors' in r, 'full metadata lacks lpath/title/authors: %r' % (r,))
            books[r['lpath']] = r
            stats['fetched'] += 1
        # _new_book_: calibre fetches the file to read its metadata itself
        for lpath, b in list(books.items()):
            if b.get('_new_book_'):
                data = self.get_file(lpath)
                check(data == b'content of ' + lpath.encode(), 'new-book file content for %s: %r' % (lpath, data))
                del b['_new_book_']
        # remember known metadata (driver: _set_known_metadata) except device-made ones
        for lpath, b in books.items():
            if b.get('_sync_type_') != 3:
                self._set_known(b)
            self.synchronize_with_db(b)
        self.last_stats = stats
        return books

    def _set_known(self, b):
        self.known[b['lpath']] = b
        if b.get('uuid'):
            self.cache[b['uuid'] + b['lpath']] = {k: v for k, v in b.items() if not k.startswith('_is_read') and k not in ('_sync_type_', '_last_read_date_')}

    def synchronize_with_db(self, b):
        """Standard / first-time sync, as in synchronize_with_db()."""
        if not (self.read_col or self.date_col):
            return
        lp = b['lpath']
        sync_type = b.get('_sync_type_')
        is_read = b.get('_is_read_')
        lr = b.get('_last_read_date_')
        changes = self.db.setdefault(lp, {})
        if sync_type == 3:
            return
        if sync_type == 2:
            check(False, 'unexpected sync type 2')
            return
        if self.read_col and '_is_read_' in b and is_read != b.get(self.read_col):
            changes[self.read_col] = is_read
        if self.date_col and '_last_read_date_' in b:
            orig = b.get(self.date_col)
            if parse(lr) != parse(orig):
                changes[self.date_col] = lr

    # ---- uploading ---------------------------------------------------------------
    def put_file(self, lpath, data, md, i, n):
        md = dict(md)
        md['lpath'] = lpath
        md['size'] = len(data)
        opcode, result = self.call_client('SEND_BOOK', {
            'lpath': lpath, 'length': len(data), 'metadata': md, 'thisBook': i, 'totalBooks': n,
            'willStreamBooks': True, 'willStreamBinary': True,
            'wantsSendOkToSendbook': self.can_send_ok, 'canSupportLpathChanges': True},
            wait_for_response=self.can_send_ok)
        if self.can_send_ok:
            if not check(opcode == 'OK', 'SEND_BOOK refused: %r' % (result,)):
                return None
            lpath = result.get('lpath', lpath)
            md['lpath'] = lpath
        pos = 0
        while pos < len(data):
            chunk = data[pos:pos + self.max_packet]
            self._send_byte_string(chunk)
            pos += len(chunk)
        self._set_known(md)
        return lpath

    def sync_booklists(self, books):
        """books: list of metadata dicts calibre wants the device to have."""
        self.call_client('SEND_BOOKLISTS', {
            'count': len(books), 'collections': {}, 'willStreamMetadata': True,
            'supportsSync': bool(self.read_col) or bool(self.date_col)}, wait_for_response=False)
        for i, b in enumerate(books):
            self.call_client('SEND_BOOK_METADATA', {
                'index': i, 'count': len(books), 'data': b,
                'supportsSync': bool(self.read_col) or bool(self.date_col)}, wait_for_response=False)
            self._set_known(b)

    def delete(self, lpaths):
        opcode, result = self.call_client('DELETE_BOOK', {'lpaths': lpaths})
        check(opcode == 'OK', 'DELETE_BOOK opcode')
        uuids = []
        for _ in lpaths:
            opcode, r = self.receive()
            check(opcode == 'OK' and 'uuid' in r, 'DELETE_BOOK per-book reply: %r' % (r,))
            uuids.append(r.get('uuid'))
        for lp in lpaths:
            b = self.known.pop(lp, None)
            if b and b.get('uuid'):
                self.cache.pop(b['uuid'] + lp, None)
        return uuids


def parse(d):
    if not d or str(d).startswith('0101-01-01'):
        return None
    return datetime.datetime.fromisoformat(d)


def book_md(uuid, title, authors, lm, **kw):
    md = {'title': title, 'authors': authors, 'uuid': uuid, 'last_modified': lm,
          'series': None, 'series_index': 1.0, 'tags': [], 'comments': None,
          'publisher': None, 'languages': [], 'rating': None, 'identifiers': {},
          'title_sort': title, 'author_sort': authors[0], 'timestamp': lm, 'pubdate': lm,
          'size': 0, 'lpath': None, 'thumbnail': None, 'cover': None, 'application_id': 1}
    md.update(kw)
    return md


def drive(c, o):
    c.open()

    # device info round trip
    di = c.device_information()
    uuid = di['device_store_uuid']
    driveinfo = dict(di)
    driveinfo.update({'location_code': 'main', 'prefix': '', 'last_library_uuid': 'lib-uuid-1',
                      'calibre_version': '8.0.0', 'date_last_connected': iso(), 'mount_point': None})
    opcode, r = c.call_client('SET_CALIBRE_DEVICE_INFO', driveinfo)
    check(opcode == 'OK', 'SET_CALIBRE_DEVICE_INFO')
    opcode, r = c.call_client('SET_CALIBRE_DEVICE_NAME', {'location_code': 'main', 'name': 'My Rosie'})
    check(opcode == 'OK', 'SET_CALIBRE_DEVICE_NAME')
    di2 = c.device_information()
    check(di2['device_store_uuid'] == uuid, 'device uuid not persisted')
    check(di2.get('device_name') == 'My Rosie', 'device name not persisted: %r' % (di2.get('device_name'),))
    opcode, r = c.call_client('SET_LIBRARY_INFO', {'libraryName': c.library, 'libraryUuid': 'lib-uuid-1', 'fieldMetadata': {}})
    check(opcode == 'OK', 'SET_LIBRARY_INFO')
    c.total_free()

    # first listing: the seeded books (if any)
    first = c.books()
    expected = [x for x in (o.seeded, o.raw) if x]
    check(sorted(first) == sorted(expected), 'initial book list %r != %r' % (sorted(first), sorted(expected)))
    if o.seeded and o.seeded in first:
        b = first[o.seeded]
        check(b.get('title') == 'Seeded Book' and b.get('authors') == ['Seed Author'], 'seeded metadata round trip: %r' % (b,))
        check(b.get('_is_read_') is True, 'seeded _is_read_ %r' % (b.get('_is_read_'),))
        check(b.get('_last_read_date_') == '2026-12-01T10:00:00+00:00', 'seeded _last_read_date_ %r' % (b.get('_last_read_date_'),))
        check(b.get('_sync_type_') == 1, 'seeded _sync_type_')
        ch = c.db.get(o.seeded, {})
        check(ch.get(o.read_col) is True, 'device read state did not reach calibre db: %r' % (ch,))
        check(parse(ch.get(o.date_col)) == parse('2026-12-01T10:00:00+00:00'), 'device read date did not reach calibre db: %r' % (ch,))
    if o.raw and o.raw in first:
        check(first[o.raw].get('_sync_type_') == 3, 'raw book should have sync type 3')
        check(c.last_stats['fetched'] == len(expected), 'first listing should have fetched everything by priKey: %r' % (c.last_stats,))

    # send two books; the first has a cover thumbnail
    jpeg = b'\xff\xd8\xff\xe0FAKEJPEG' + bytes(range(64)) + b'\xff\xd9'
    a_lp = 'Author One/Alpha - Author One.epub'
    b_lp = 'beta.pdf'
    a_data = b'ALPHA' * 3000 + b'end'  # larger than one packet
    b_data = b'%PDF-beta'
    a_md = book_md('uuid-alpha', 'Alpha', ['Author One'], '2026-12-02T09:00:00+00:00',
                   series='Saga', series_index=2.5, tags=['fantasy', 'epic'],
                   thumbnail=[120, 160, base64.b64encode(jpeg).decode()])
    b_md = book_md('uuid-beta', 'Beta', ['Author Two', 'Author Three'], '2026-12-02T09:30:00+00:00')
    for md in (a_md, b_md):
        md[o.read_col] = None
        md[o.date_col] = None
    check(c.put_file(a_lp, a_data, a_md, 0, 2) == a_lp, 'upload A')
    check(c.put_file(b_lp, b_data, b_md, 1, 2) == b_lp, 'upload B')
    # sync_booklists: calibre now says A is read (set in calibre) and B is unread
    a_md2 = dict(a_md, lpath=a_lp, size=len(a_data), **{o.read_col: True, o.date_col: '2026-12-05T08:00:00+00:00'})
    b_md2 = dict(b_md, lpath=b_lp, size=len(b_data), **{o.read_col: False, o.date_col: None})
    c.sync_booklists([a_md2, b_md2])

    # second listing: A and B come from calibre's cache, nothing is fetched
    second = c.books()
    check(sorted(second) == sorted(expected + [a_lp, b_lp]), 'second book list: %r' % (sorted(second),))
    # books without a uuid (device-made metadata) are never cache hits, as in the driver
    check(c.last_stats['fetched'] == (1 if o.raw else 0), 'second listing should be cached: %r' % (c.last_stats,))
    if a_lp in second:
        check(second[a_lp].get('_is_read_') is True, 'A read state after calibre push: %r' % (second[a_lp].get('_is_read_'),))
        check(parse(second[a_lp].get('_last_read_date_')) == parse('2026-12-05T08:00:00+00:00'), 'A read date')
        check(c.db.get(a_lp, {}) == {}, 'calibre db must not change for A: %r' % (c.db.get(a_lp),))
    if b_lp in second:
        check(c.db.get(b_lp, {}) == {}, 'calibre db must not change for B: %r' % (c.db.get(b_lp),))

    # update metadata of B (title + new last_modified) and look at the device's real copy
    b_md3 = dict(b_md2, title='Beta Revised', tags=['updated'], last_modified='2026-12-03T10:00:00+00:00')
    c.sync_booklists([b_md3])
    third = c.books(use_cache=False)  # willUseCachedMetadata false: full metadata streams
    check(c.last_stats['fetched'] == len(third), 'uncached listing must stream everything')
    if b_lp in third:
        b = third[b_lp]
        check(b.get('title') == 'Beta Revised' and b.get('tags') == ['updated'], 'B update not stored: %r' % (b.get('title'),))
        check(b.get('last_modified') == '2026-12-03T10:00:00+00:00', 'B last_modified')
        check(b.get('authors') == ['Author Two', 'Author Three'], 'B authors')
    if a_lp in third:
        a = third[a_lp]
        check(a.get('series') == 'Saga' and a.get('series_index') == 2.5 and a.get('tags') == ['fantasy', 'epic'], 'A series/tags: %r' % (a,))
        check(a.get('uuid') == 'uuid-alpha', 'A uuid')
        check(a.get(o.read_col) is True, 'A column value round trip')
        check('thumbnail' not in a or not a['thumbnail'], 'device should not echo thumbnails')
        check(a.get('size') == len(a_data), 'A size')

    # fetch a book back from the device
    check(c.get_file(a_lp) == a_data, 'GET_BOOK_FILE_SEGMENT content')

    # misc keep-alives
    opcode, r = c.call_client('NOOP', {})
    check(opcode == 'OK', 'NOOP reply')
    opcode, r = c.call_client('DISPLAY_MESSAGE', {'messageKind': MESSAGE_SHOW_TOAST, 'message': 'hi from fake calibre'})
    check(opcode == 'OK', 'toast reply')

    # delete B
    uuids = c.delete([b_lp])
    check(uuids == ['uuid-beta'], 'delete uuid reply: %r' % (uuids,))
    fourth = c.books()
    check(sorted(fourth) == sorted(expected + [a_lp]), 'book list after delete: %r' % (sorted(fourth),))

    # eject
    opcode, r = c.call_client('NOOP', {'ejecting': True})
    check(opcode == 'OK', 'eject reply')
    c.sock.close()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--password', default='')
    ap.add_argument('--expect-bad-password', action='store_true')
    ap.add_argument('--seeded', default='')
    ap.add_argument('--raw', default='')
    ap.add_argument('--read-col', dest='read_col', default='#read')
    ap.add_argument('--date-col', dest='date_col', default='#read_date')
    ap.add_argument('ports', nargs='+', type=int)
    o = ap.parse_args()

    # TCP listener on a random port (driver: _attach_to_port, listen(1))
    ls = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    ls.bind(('127.0.0.1', 0))
    ls.listen(1)
    tcp_port = ls.getsockname()[1]

    # UDP: first free port of the list, like the driver
    us = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp_port = 0
    for p in o.ports:
        try:
            us.bind(('127.0.0.1', p))
            udp_port = p
            break
        except OSError:
            continue
    if not udp_port:
        print('FAIL: could not bind any UDP port', flush=True)
        return 2

    def responder():  # ConnectionListener.run(): reply to any datagram
        while True:
            packet = us.recvfrom(100)
            message = (ZEROCONF_CLIENT_STRING + ' (on ' + socket.gethostname().partition('.')[0] + ');'
                       + '8080' + ',' + str(tcp_port)).encode('utf-8')
            us.sendto(message, packet[1])

    threading.Thread(target=responder, daemon=True).start()
    print('READY %d %d' % (udp_port, tcp_port), flush=True)

    ls.settimeout(30)
    try:
        conn, _ = ls.accept()
    except socket.timeout:
        print('FAIL: no device connected within 30s', flush=True)
        return 2
    conn.settimeout(20)
    c = Calibre(conn, o)
    try:
        drive(c, o)
    except SystemExit:
        raise
    except Exception as e:  # noqa
        import traceback
        traceback.print_exc()
        check(False, 'session aborted: %r' % (e,))
    if failures:
        print('%d check(s) failed' % len(failures), flush=True)
        return 1
    print('ALL CHECKS PASSED', flush=True)
    return 0


if __name__ == '__main__':
    sys.exit(main())
