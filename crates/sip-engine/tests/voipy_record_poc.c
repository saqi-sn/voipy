/* Test-only baresip v4.6.0 filter. Fixed format: mono 8 kHz signed LE PCM. */
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdio.h>
#include <unistd.h>
#include <re.h>
#include <rem.h>
#include <baresip.h>

static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static const struct audio *connected;
static int files[2] = {-1, -1};
static unsigned segment;
static bool failed;
static enum { FAULT_OFF, FAULT_ARMED, FAULT_INJECTED } rx_fault;
static char directory[512];

/* Called with lock held. Keep partials for inspection even on failure. */
static void stop(void)
{
	for (size_t i = 0; i < RE_ARRAY_SIZE(files); ++i) {
		if (files[i] < 0)
			continue;
		if (close(files[i]))
			failed = true;
		files[i] = -1;
	}
}

static int start_cmd(struct re_printf *pf, void *arg)
{
	(void)arg;
	const char *result = "not connected\n";
	pthread_mutex_lock(&lock);
	if (files[0] >= 0) {
		result = "already recording\n";
	}
	else if (connected) {
		++segment;
		failed = false;
		rx_fault = FAULT_OFF;
		for (size_t i = 0; i < RE_ARRAY_SIZE(files); ++i) {
			char path[600];
			snprintf(path, sizeof(path), "%s/%u-%s.pcm.partial",
				 directory, segment, i ? "rx" : "tx");
			files[i] = open(path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0600);
			if (files[i] < 0) {
				failed = true;
				break;
			}
		}
		if (failed)
			stop();
		result = failed ? "recording failed\n" : "recording started\n";
	}
	pthread_mutex_unlock(&lock);
	return re_hprintf(pf, "%s", result);
}

static int stop_cmd(struct re_printf *pf, void *arg)
{
	(void)arg;
	pthread_mutex_lock(&lock);
	bool active = files[0] >= 0;
	stop();
	const char *result = failed ? "recording failed\n" :
		(active ? "recording stopped\n" : "not recording\n");
	pthread_mutex_unlock(&lock);
	return re_hprintf(pf, "%s", result);
}

/* Idempotently arm the next receive write and report when it has failed. */
static int fail_rx_cmd(struct re_printf *pf, void *arg)
{
	(void)arg;
	pthread_mutex_lock(&lock);
	if (rx_fault == FAULT_OFF && files[1] >= 0)
		rx_fault = FAULT_ARMED;
	const char *result = rx_fault == FAULT_INJECTED ? "receive ENOSPC injected\n" :
		(rx_fault == FAULT_ARMED ? "receive ENOSPC armed\n" : "not recording\n");
	pthread_mutex_unlock(&lock);
	return re_hprintf(pf, "%s", result);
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
		stop();
		connected = NULL;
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

/* Called with lock held. Inject the same result as a failed write(2). */
static ssize_t write_track(size_t direction, const char *data, size_t size)
{
	if (direction == 1 && rx_fault == FAULT_ARMED) {
		rx_fault = FAULT_INJECTED;
		errno = ENOSPC;
		return -1;
	}
	return write(files[direction], data, size);
}

static void capture(const struct audio *audio, size_t direction, const struct auframe *frame)
{
	pthread_mutex_lock(&lock);
	if (connected == audio && files[direction] >= 0) {
		if (frame->fmt != AUFMT_S16LE || frame->srate != 8000 || frame->ch != 1) {
			failed = true;
		}
		else {
			const char *data = frame->sampv;
			size_t remaining = auframe_size(frame);
			while (remaining) {
				ssize_t n = write_track(direction, data, remaining);
				if (n < 0 && errno == EINTR)
					continue;
				if (n <= 0) {
					failed = true;
					break;
				}
				data += n;
				remaining -= (size_t)n;
			}
		}
		if (failed)
			stop();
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
	{"voipy_rec_fail_rx", 0, 0, "Inject receive ENOSPC in PoC recording", fail_rx_cmd},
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
	aufilt_register(baresip_aufiltl(), &filter);
	return 0;
}

static int module_close(void)
{
	aufilt_unregister(&filter);
	bevent_unregister(call_event);
	cmd_unregister(baresip_commands(), commands);
	pthread_mutex_lock(&lock);
	stop();
	pthread_mutex_unlock(&lock);
	return 0;
}

EXPORT_SYM const struct mod_export exports = {
	"voipy_record_poc", "filter", module_init, module_close,
};
