"""The relay of smoke.sh: breaks one reply between an editor and its Server.

Passes whole frames on, and closes the old link before it takes the next,
but for `undo`: there the Server hears of the end once the scene has seen
the row that speaks of it, and for `held` and `viewer`: there only when the
relay ends.
"""
import os, socket, sys, threading, time

def frame(sock):
    size = sock.recv(4, socket.MSG_WAITALL)
    if not size:
        return None
    count = int.from_bytes(size, 'little')
    return size + sock.recv(count, socket.MSG_WAITALL)

def target(request):
    if name == "viewer":
        return True
    # Skip the size and sequence. An undo is `seen.step`: method 0, 9 bytes.
    if name in ("undo", "held", "oversized"):
        return request[12:14] + request[30:36] == b'\x01\x04\0\0\x09\0\0\0'
    return request[12:14] == b'\x01\x0a'  # Request, Info

def hear(old):
    while not os.path.exists(trigger + "-seen"):
        time.sleep(0.01)
    old.shutdown(socket.SHUT_RDWR)

path, server, trigger, name = sys.argv[1:]
broken = False
with socket.socket(socket.AF_UNIX) as listener:
    # The name appears once a Connect is taken: the shell waits for it.
    listener.bind(path + ".new")
    listener.listen()
    os.rename(path + ".new", path)
    for attempt in range(2):
        client, _ = listener.accept()
        with client, socket.socket(socket.AF_UNIX) as upstream:
            upstream.connect(server)
            if name in ("undo", "held", "viewer") and attempt == 0:
                # The Server hears late that this link ended.
                kept = upstream.dup()
            while request := frame(client):
                upstream.sendall(request)
                answer = frame(upstream)
                if not broken and target(request) and os.path.exists(trigger):
                    broken = True
                    if name == "viewer":
                        break  # Its reply does not come at all.
                    if name == "undo":
                        threading.Thread(target=hear, args=(kept,)).start()
                    answer = b'\x01\0\0\0\xff'
                    if name == "oversized":
                        answer = (32 * 1024 * 1024).to_bytes(4, "little")
                elif broken and attempt == 1 and request[12] == 0:  # Connect
                    if os.path.exists(trigger):
                        os.unlink(trigger)
                    if name == "twice":
                        answer = b'\x01\0\0\0\xff'
                client.sendall(answer)
