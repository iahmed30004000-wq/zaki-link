'use strict';
// Every user-facing string of the mobile viewer (Arabic only; «Zaki Link» is the only Latin text).
// Wording is reused from the desktop app (app/ui/i18n.js) wherever it is identical.
window.I18N_AR = {
  tagline: 'وصول عن بُعد',
  voice_toggle: 'محادثة صوتية (ابدأ / أنهِ)', voice_mute: 'كتم ميكروفونك / تشغيله',
  voice_ask_title: 'طلب محادثة صوتية', accept: 'قبول', reject: 'رفض',
  voice_ask_body: '{name} يطلب محادثة صوتية. عند القبول يُفتح ميكروفونك ويسمع كل منكما الآخر، وتقدر تكتم ميكروفونك أو تنهي المحادثة بأي وقت.',
  voice_asking: 'طلبت محادثة صوتية، بانتظار موافقة الطرف الآخر…',
  voice_denied: 'رفض الطرف الآخر المحادثة الصوتية', voice_missed: 'انتهى طلب المحادثة الصوتية دون رد',
  voice_timeout: 'لم يرد الطرف الآخر على طلب المحادثة الصوتية',
  voice_started: 'بدأت المحادثة الصوتية', voice_stopped: 'انتهت المحادثة الصوتية',
  voice_live: 'مفتوح', voice_muted: 'مكتوم', voice_peer_muted: 'الطرف الآخر كتم ميكروفونه',
  voice_unsupported: 'المحادثة الصوتية غير مدعومة في هذا المتصفح',
  voice_err_perm: 'لم يُسمح للمتصفح بالميكروفون. اسمح به من إعدادات الموقع ثم أعد المحاولة.',
  voice_err_none: 'لا يوجد ميكروفون في هذا الجهاز', voice_err_other: 'تعذّر فتح الميكروفون',
  connect_hint: 'اكتب رقم الجهاز البعيد وكلمة المرور الظاهرَين في تطبيق Zaki Link على ذلك الجهاز. لن يبدأ الاتصال قبل موافقة صاحب الجهاز.',
  remote_id: 'رقم الجهاز أو اسم المستخدم', password: 'كلمة المرور',
  connect: 'اتصال', connecting: 'جارٍ الاتصال…',
  waiting_accept: 'بانتظار موافقة الطرف الآخر…', waiting_screen: 'بانتظار الشاشة…',
  aq_on: 'الإنترنت بطيء: خُفّضت الجودة مؤقتاً لتبقى الصورة سلسة', aq_off: 'عادت الجودة التي اخترتها',
  server_on: 'متصل', server_off: 'غير متصل بالسيرفر', server_wait: 'جارٍ الاتصال بالسيرفر…',
  insecure: 'هذا التطبيق يحتاج اتصالاً آمناً (https). افتح الرابط الآمن للسيرفر ثم أعد المحاولة.',
  install_hint: 'للتثبيت كتطبيق: من قائمة المتصفح اختر «إضافة إلى الشاشة الرئيسية».',

  // top bar
  quality: 'الجودة', q_speed: 'سرعة', q_balanced: 'متوازن',
  keyboard: 'لوحة المفاتيح', special_keys: 'مفاتيح خاصة', chat: 'محادثة', clipboard: 'الحافظة',
  fullscreen: 'ملء الشاشة', disconnect: 'قطع الاتصال', close: 'إغلاق',
  touch_mode: 'وضع اللمس', mode_trackpad: 'لوحة لمس', mode_direct: 'لمس مباشر',
  mode_trackpad_on: 'وضع لوحة اللمس: حرّك إصبعك لتحريك المؤشر',
  mode_direct_on: 'وضع اللمس المباشر: المؤشر يتبع إصبعك',
  reset_zoom: 'إعادة حجم الشاشة', remote_screen: 'شاشة الجهاز البعيد',
  kbd_lang: 'تبديل لغة الكيبورد على الجهاز البعيد', lang_sent: 'تم إرسال تبديل لغة الكيبورد',
  view_only_note: 'مشاهدة فقط (التحكم غير مسموح)',

  // special keys (labels only, the key codes are in the code)
  k_esc: 'خروج', k_tab: 'تبويب ⇥', k_enter: 'إدخال ↵', k_back: 'مسح ⌫', k_del: 'حذف',
  k_home: 'بداية', k_end: 'نهاية', k_pgup: 'صفحة ▲', k_pgdn: 'صفحة ▼',
  k_ctrl: 'تحكم', k_alt: 'بديل', k_shift: 'تحويل', k_win: 'ويندوز ⊞',
  k_copy: 'نسخ (على الجهاز)', k_paste: 'لصق (على الجهاز)', k_all: 'تحديد الكل',
  k_fn: 'ف', mods_hint: 'المفاتيح المضيئة تُرسَل مع المفتاح التالي ثم تُحرَّر',

  // clipboard + chat
  device_name: 'هاتف',
  paste: 'لصق', paste_hint: 'ينسخ نص هاتفك إلى حافظة الجهاز البعيد؛ ثم الصقه هناك من «لصق (على الجهاز)» في المفاتيح الخاصة. يلزم أن تكون مزامنة الحافظة مفعّلة على ذلك الجهاز.',
  paste_sent: 'تم إرسال النص إلى الجهاز البعيد', paste_empty: 'الحافظة فارغة',
  paste_blocked: 'المتصفح منع قراءة الحافظة: الصق النص هنا ثم اضغط «إرسال»',
  paste_box: 'الصق النص هنا',
  arabic_hint: 'كتابة العربية تعمل عبر حافظة الجهاز البعيد: فعّل «مزامنة الحافظة» على ذلك الجهاز، وإلا قد يُلصَق فيه نص قديم من حافظته.',
  clip_in: 'وصل نص من الجهاز البعيد', copy: 'نسخ', copied: 'تم النسخ', copy_failed: 'تعذّر النسخ',
  chat_room: 'محادثة', type_message: 'اكتب رسالة…', send: 'إرسال', me: 'أنا',
  file_declined: 'وصل طلب ملف: نقل الملفات غير مدعوم في تطبيق الجوال',

  // link state / ending
  desk_protected: 'الجهاز على شاشة القفل أو نافذة UAC: لا تُعرض هنا',
  link_down: 'جارٍ إعادة الاتصال', peer_down: 'الطرف الآخر انقطع اتصاله… بانتظار عودته',
  link_back: 'عاد الاتصال',
  ended: 'انتهت الجلسة', ended_peer: 'قطع الطرف الآخر الاتصال', ended_replaced: 'تم استبدال الجلسة',
  ended_timeout: 'انتهت الجلسة لأن الطرف الآخر لم يعد خلال دقيقتين',
  ended_lost: 'انتهت الجلسة، يرجى الاتصال من جديد',
  err_conn_lost: 'تعذّرت إعادة الاتصال، انتهت الجلسة',
  leave_warn: 'الجلسة مفتوحة حالياً',

  // errors (same wording as the desktop app)
  err_offline: 'الجهاز غير متصل أو الرقم غير صحيح', err_bad_password: 'كلمة المرور غير صحيحة',
  err_updating: 'الجهاز الآخر يثبّت تحديثاً الآن، حاول بعد دقيقة', err_updating_wait: 'الجهاز الآخر يثبّت تحديثاً الآن. سنعيد المحاولة تلقائياً حتى يعود.', ended_restarted: 'أُعيد تشغيل التطبيق على الجهاز الآخر، فانتهت الجلسة',
  err_rejected: 'تم رفض الاتصال', err_busy: 'الجهاز مشغول بجلسة أخرى', err_locked: 'محاولات خاطئة كثيرة، حاول بعد دقيقة',
  err_timeout: 'انتهت مهلة الاتصال', err_invalid_id: 'أدخل رقماً من 9 خانات', err_invalid_target: 'اكتب رقماً من 9 خانات أو اسم مستخدم', err_unknown_user: 'ما في جهاز بهذا الاسم', err_no_password: 'أدخل كلمة المرور',
  err_self: 'لا يمكنك الاتصال بجهازك نفسه', err_rate: 'محاولات كثيرة، انتظر قليلاً',
  err_not_connected: 'غير متصل بالسيرفر', err_denied: 'رفض صاحب الجهاز الاتصال',
  err_frame: 'وصل إطار بحجم غير مقبول وتم تجاهله',
};
