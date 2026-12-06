/* Test-only baresip v4.6.0 filter. Fixed format: mono 8 kHz signed LE PCM. */
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
#include <re.h>
#include <rem.h>
#include <baresip.h>

enum { QUEUE_CAPACITY = 128, FRAME_CAPACITY = 2048, COMPLETION_CAPACITY = 16 };
struct completion {
	unsigned segment;
	const char *result;
};
struct packet {
	size_t direction, size;
	char data[FRAME_CAPACITY];
};

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t changed = PTHREAD_COND_INITIALIZER;
static pthread_t worker;
static const struct audio *connected;
static struct packet queue[QUEUE_CAPACITY];
static size_t head, count;
static unsigned segment;
static struct completion completions[COMPLETION_CAPACITY];
static size_t completion_head, completion_count;
static enum { IDLE, OPENING, CAPTURING, FINISHING } state;
static bool cancel_open;
static enum { GATE_OFF, GATE_OPEN, GATE_CLOSE } io_gate;
static bool io_blocked;
static int failure;
static bool quitting;
static enum { FAULT_OFF, FAULT_ARMED, FAULT_INJECTED } rx_fault, stall;
static char directory[512];

static int open_tracks(int files[2], unsigned id)
{
	for (size_t i = 0; i < 2; ++i) {
		char path[600];
		snprintf(path, sizeof(path), "%s/%u-%s.pcm.partial",
			 directory, id, i ? "rx" : "tx");
		files[i] = open(path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
		if (files[i] < 0)
			return errno;
	}
	return 0;
}

static ssize_t write_track(int fd, const char *data, size_t size, bool inject)
{
	if (inject) {
		errno = ENOSPC;
		return -1;
	}
	return write(fd, data, size);
}

static int write_packet(int fd, const struct packet *packet, bool inject)
{
	size_t offset = 0;
	while (offset < packet->size) {
		ssize_t n = write_track(fd, packet->data + offset,
					packet->size - offset, inject);
		if (n < 0 && errno == EINTR)
			continue;
		if (n <= 0)
			return n < 0 ? errno : EIO;
		offset += (size_t)n;
	}
	return 0;
}

/* Start reserves space for both of its possible notifications. */
static void complete(const char *result)
{
	completions[(completion_head + completion_count) % COMPLETION_CAPACITY] =
		(struct completion){segment, result};
	++completion_count;
}

static const char *terminal_result(void)
{
	switch (failure) {
	case 0: return cancel_open ? "recording cancelled" : "recording stopped";
	case ENOBUFS: return "recording failed: queue full";
	default: return "recording failed";
	}
}

/* Test gate at an I/O boundary. Waiting releases the queue lock just as I/O does. */
static void wait_io_gate(bool opening)
{
	while (io_gate == (opening ? GATE_OPEN : GATE_CLOSE)) {
		io_blocked = true;
		pthread_cond_wait(&changed, &lock);
	}
	io_blocked = false;
}

/* The worker owns both descriptors. Never hold the queue lock across I/O. */
static void *writer(void *arg)
{
	(void)arg;
	int files[2] = {-1, -1};
	pthread_mutex_lock(&lock);
	while (!quitting) {
		if (state == OPENING) {
			unsigned id = segment;
			wait_io_gate(true);
			bool cancelled = cancel_open;
			pthread_mutex_unlock(&lock);
			int err = cancelled ? 0 : open_tracks(files, id);
			pthread_mutex_lock(&lock);
			failure = err;
			state = failure || cancel_open ? FINISHING : CAPTURING;
			if (state == CAPTURING)
				complete("recording started");
		}
		else if (state == FINISHING && (failure || !count)) {
			count = 0;
			wait_io_gate(false);
			pthread_mutex_unlock(&lock);
			int err = 0;
			for (size_t i = 0; i < RE_ARRAY_SIZE(files); ++i) {
				if (files[i] >= 0 && close(files[i]) && !err)
					err = errno;
				files[i] = -1;
			}
			pthread_mutex_lock(&lock);
			if (!failure)
				failure = err;
			complete(terminal_result());
			state = IDLE;
			pthread_cond_broadcast(&changed);
		}
		else if (state == CAPTURING && stall != FAULT_OFF) {
			stall = FAULT_INJECTED;
			pthread_cond_wait(&changed, &lock);
		}
		else if (count) {
			struct packet packet = queue[head];
			head = (head + 1) % QUEUE_CAPACITY;
			--count;
			bool inject = packet.direction == 1 && rx_fault == FAULT_ARMED;
			pthread_mutex_unlock(&lock);
			int err = write_packet(files[packet.direction], &packet, inject);
			pthread_mutex_lock(&lock);
			if (inject)
				rx_fault = FAULT_INJECTED;
			if (err) {
				if (!failure)
					failure = err;
				state = FINISHING;
			}
		}
		else {
			pthread_cond_wait(&changed, &lock);
		}
	}
	pthread_mutex_unlock(&lock);
	return NULL;
}

static void request_stop(void)
{
	if (state == OPENING)
		cancel_open = true;
	else if (state == CAPTURING)
		state = FINISHING;
	pthread_cond_broadcast(&changed);
}

static int start_cmd(struct re_printf *pf, void *arg)
{
	(void)arg;
	const char *rejection = NULL;
	unsigned id = 0;
	pthread_mutex_lock(&lock);
	if (!connected)
		rejection = "not connected";
	else if (state != IDLE)
		rejection = "recording busy";
	else if (completion_count > COMPLETION_CAPACITY - 2)
		rejection = "recording completions pending";
	else {
		id = ++segment;
		failure = 0;
		cancel_open = false;
		rx_fault = stall = FAULT_OFF;
		state = OPENING;
		pthread_cond_broadcast(&changed);
	}
	pthread_mutex_unlock(&lock);
	return rejection ? re_hprintf(pf, "%s\n", rejection) :
		re_hprintf(pf, "%u start requested\n", id);
}

static int stop_cmd(struct re_printf *pf, void *arg)
{
	(void)arg;
	pthread_mutex_lock(&lock);
	bool active = state != IDLE;
	unsigned id = segment;
	if (active)
		request_stop();
	pthread_mutex_unlock(&lock);
	return active ? re_hprintf(pf, "%u stop requested\n", id) :
		re_hprintf(pf, "not recording\n");
}

static int next_cmd(struct re_printf *pf, void *arg)
{
	(void)arg;
	struct completion next = {0};
	pthread_mutex_lock(&lock);
	if (completion_count) {
		next = completions[completion_head];
		completion_head = (completion_head + 1) % COMPLETION_CAPACITY;
		--completion_count;
	}
	pthread_mutex_unlock(&lock);
	return next.result ? re_hprintf(pf, "%u %s\n", next.segment, next.result) :
		re_hprintf(pf, "no completion\n");
}

/* Idempotently arm the next receive write and report when it has failed. */
static int fail_rx_cmd(struct re_printf *pf, void *arg)
{
	(void)arg;
	pthread_mutex_lock(&lock);
	if (rx_fault == FAULT_OFF && state == CAPTURING)
		rx_fault = FAULT_ARMED;
	const char *result = rx_fault == FAULT_INJECTED ? "receive ENOSPC injected\n" :
		(rx_fault == FAULT_ARMED ? "receive ENOSPC armed\n" : "not recording\n");
	pthread_mutex_unlock(&lock);
	return re_hprintf(pf, "%s", result);
}

/* Pause the worker, not the callbacks, until the queue overflows or stop drains it. */
static int stall_cmd(struct re_printf *pf, void *arg)
{
	(void)arg;
	pthread_mutex_lock(&lock);
	if (stall == FAULT_OFF && state == CAPTURING) {
		stall = FAULT_ARMED;
		pthread_cond_broadcast(&changed);
	}
	const char *result = failure == ENOBUFS ? "recording queue full\n" :
		state != CAPTURING ? "not recording\n" :
		stall == FAULT_INJECTED ? "writer stalled\n" : "writer stall armed\n";
	pthread_mutex_unlock(&lock);
	return re_hprintf(pf, "%s", result);
}

static int gate_cmd(struct re_printf *pf, void *arg)
{
	const struct cmd_arg *command = arg;
	if (!command || !command->prm)
		return re_hprintf(pf, "invalid gate\n");
	const char *result = "invalid gate";
	pthread_mutex_lock(&lock);
	if (!strcmp(command->prm, "open") && state == IDLE && io_gate == GATE_OFF) {
		io_gate = GATE_OPEN;
		result = "armed";
	}
	else if (!strcmp(command->prm, "close") && state == CAPTURING && io_gate == GATE_OFF) {
		io_gate = GATE_CLOSE;
		result = "armed";
	}
	else if (!strcmp(command->prm, "status")) {
		result = io_blocked ? "blocked" : "not blocked";
	}
	else if (!strcmp(command->prm, "release")) {
		io_gate = GATE_OFF;
		pthread_cond_broadcast(&changed);
		result = "released";
	}
	pthread_mutex_unlock(&lock);
	return re_hprintf(pf, "%s\n", result);
}

static void call_event(enum bevent_ev ev, struct bevent *event, void *arg)
{
	(void)arg;
	if (ev != BEVENT_CALL_ESTABLISHED && ev != BEVENT_CALL_CLOSED)
		return;
	struct call *call = bevent_get_call(event);
	if (!call)
		return;
	const struct audio *audio = call_audio(call);
	pthread_mutex_lock(&lock);
	if (ev == BEVENT_CALL_ESTABLISHED && !connected)
		connected = audio;
	else if (ev == BEVENT_CALL_CLOSED && connected == audio) {
		connected = NULL;
		request_stop();
	}
	pthread_mutex_unlock(&lock);
}

#define DIRECTION(T, N) \
struct N { struct aufilt_##T##_st base; const struct audio *audio; }; \
static void N##_destroy(void *arg) { struct N *st = arg; list_unlink(&st->base.le); } \
static int N##_update(struct aufilt_##T##_st **out, void **ctx, \
	const struct aufilt *filter, struct aufilt_prm *prm, const struct audio *audio) \
{ \
	(void)ctx; (void)filter; (void)prm; \
	if (*out) return 0; \
	struct N *st = mem_zalloc(sizeof(*st), N##_destroy); \
	if (!st) return ENOMEM; \
	st->audio = audio; \
	*out = &st->base; \
	return 0; \
}

DIRECTION(enc, tx)
DIRECTION(dec, rx)

static void capture(const struct audio *audio, size_t direction, const struct auframe *frame)
{
	pthread_mutex_lock(&lock);
	if (connected == audio && state == CAPTURING) {
		size_t size = auframe_size(frame);
		if (frame->fmt != AUFMT_S16LE || frame->srate != 8000 || frame->ch != 1)
			failure = EINVAL;
		else if (size > FRAME_CAPACITY)
			failure = EMSGSIZE;
		else if (size && count == QUEUE_CAPACITY)
			failure = ENOBUFS;
		else if (size) {
			struct packet *packet = &queue[(head + count) % QUEUE_CAPACITY];
			packet->direction = direction;
			packet->size = size;
			memcpy(packet->data, frame->sampv, size);
			++count;
			pthread_cond_signal(&changed);
		}
		if (failure) {
			state = FINISHING;
			pthread_cond_broadcast(&changed);
		}
	}
	pthread_mutex_unlock(&lock);
}

static int encode(struct aufilt_enc_st *st, struct auframe *frame)
{
	capture(((struct tx *)st)->audio, 0, frame);
	return 0;
}

static int decode(struct aufilt_dec_st *st, struct auframe *frame)
{
	capture(((struct rx *)st)->audio, 1, frame);
	return 0;
}

static struct aufilt filter = {
	.name = "voipy_record_poc", .encupdh = tx_update, .ench = encode,
	.decupdh = rx_update, .dech = decode,
};
static const struct cmd commands[] = {
	{"voipy_rec_start", 0, 0, "Start PoC recording", start_cmd},
	{"voipy_rec_stop", 0, 0, "Stop PoC recording", stop_cmd},
	{"voipy_rec_next", 0, 0, "Read next PoC recording completion", next_cmd},
	{"voipy_rec_gate", 0, CMD_PRM, "Gate PoC recording open or close", gate_cmd},
	{"voipy_rec_fail_rx", 0, 0, "Inject receive ENOSPC in PoC recording", fail_rx_cmd},
	{"voipy_rec_stall", 0, 0, "Stall the PoC recording writer", stall_cmd},
};

static int module_init(void)
{
	int err = conf_get_str(conf_cur(), "voipy_record_dir", directory, sizeof(directory));
	if (err)
		return err;
	err = cmd_register(baresip_commands(), commands, RE_ARRAY_SIZE(commands));
	if (err)
		return err;
	err = bevent_register(call_event, NULL);
	if (err) {
		cmd_unregister(baresip_commands(), commands);
		return err;
	}
	err = pthread_create(&worker, NULL, writer, NULL);
	if (err) {
		bevent_unregister(call_event);
		cmd_unregister(baresip_commands(), commands);
		return err;
	}
	aufilt_register(baresip_aufiltl(), &filter);
	return 0;
}

static int module_close(void)
{
	aufilt_unregister(&filter);
	bevent_unregister(call_event);
	cmd_unregister(baresip_commands(), commands);
	pthread_mutex_lock(&lock);
	io_gate = GATE_OFF;
	request_stop();
	while (state != IDLE)
		pthread_cond_wait(&changed, &lock);
	quitting = true;
	pthread_cond_broadcast(&changed);
	pthread_mutex_unlock(&lock);
	pthread_join(worker, NULL);
	return 0;
}

EXPORT_SYM const struct mod_export exports = {
	"voipy_record_poc", "filter", module_init, module_close,
};
