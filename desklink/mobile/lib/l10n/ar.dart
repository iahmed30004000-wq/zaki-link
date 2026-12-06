// Every user-facing string of the app, Arabic only, in this ONE file («Zaki Link» is the only Latin text).
// Wording is reused from the phone page (server/mobile/i18n-ar.js) wherever it is identical.
// Use it as `t('key')` or `t('key', {'name': x})` for {name} placeholders.

const Map<String, String> kAr = {
  'app_name': 'Zaki Link',
  'tagline': 'وصول عن بُعد',
  'connect_hint':
      'اكتب رقم الجهاز البعيد وكلمة المرور الظاهرَين في تطبيق Zaki Link على ذلك الجهاز. لن يبدأ الاتصال قبل موافقة صاحب الجهاز.',
  'remote_id': 'رقم الجهاز البعيد',
  'password': 'كلمة المرور',
  'connect': 'اتصال',
  'connecting': 'جارٍ الاتصال…',
  'waiting_accept': 'بانتظار موافقة الطرف الآخر…',
  'waiting_screen': 'بانتظار الشاشة…',
  'server_on': 'متصل',
  'server_off': 'غير متصل بالسيرفر',
  'server_wait': 'جارٍ الاتصال بالسيرفر…',
  'my_id': 'رقم هذا الهاتف',
  'show_password': 'إظهار كلمة المرور',
  'hide_password': 'إخفاء كلمة المرور',

  // top bar
  'quality': 'الجودة',
  'q_speed': 'سرعة',
  'q_balanced': 'متوازن',
  'q_custom': 'مخصص',
  'keyboard': 'لوحة المفاتيح',
  'special_keys': 'مفاتيح خاصة',
  'send_text': 'إرسال نص',
  'disconnect': 'قطع الاتصال',
  'close': 'إغلاق',
  'touch_mode': 'وضع اللمس',
  'mode_trackpad': 'لوحة لمس',
  'mode_direct': 'لمس مباشر',
  'mode_trackpad_on': 'وضع لوحة اللمس: حرّك إصبعك لتحريك المؤشر',
  'mode_direct_on': 'وضع اللمس المباشر: المؤشر يتبع إصبعك',
  'reset_zoom': 'إعادة حجم الشاشة',
  'kbd_lang': 'تبديل لغة الكيبورد على الجهاز البعيد',
  'lang_sent': 'تم إرسال تبديل لغة الكيبورد',
  'view_only_note': 'مشاهدة فقط (التحكم غير مسموح)',
  'aq_on': 'الإنترنت بطيء: خُفّضت الجودة مؤقتاً لتبقى الصورة سلسة',
  'aq_off': 'عادت الجودة التي اخترتها',

  // special keys
  'k_esc': 'خروج',
  'k_tab': 'تبويب ⇥',
  'k_enter': 'إدخال ↵',
  'k_back': 'مسح ⌫',
  'k_del': 'حذف',
  'k_home': 'بداية',
  'k_end': 'نهاية',
  'k_pgup': 'صفحة ▲',
  'k_pgdn': 'صفحة ▼',
  'k_ctrl': 'تحكم',
  'k_alt': 'بديل',
  'k_shift': 'تحويل',
  'k_win': 'ويندوز ⊞',
  'k_copy': 'نسخ (على الجهاز)',
  'k_paste': 'لصق (على الجهاز)',
  'k_all': 'تحديد الكل',
  'k_fn': 'ف',
  'mods_hint': 'المفاتيح المضيئة تُرسَل مع المفتاح التالي ثم تُحرَّر',

  // text to the other PC
  'device_name': 'هاتف',
  'paste_box': 'اكتب أو الصق النص هنا',
  'paste_send': 'إرسال ولصق',
  'paste_hint':
      'يُنسخ النص إلى حافظة الجهاز البعيد ثم يُلصَق هناك. يلزم أن تكون مزامنة الحافظة مفعّلة على ذلك الجهاز.',
  'paste_sent': 'تم إرسال النص إلى الجهاز البعيد',
  'paste_empty': 'اكتب نصاً أولاً',
  'arabic_hint':
      'كتابة العربية تعمل عبر حافظة الجهاز البعيد: فعّل «مزامنة الحافظة» على ذلك الجهاز، وإلا قد يُلصَق فيه نص قديم من حافظته.',

  // link state / ending
  'desk_protected': 'الجهاز على شاشة القفل أو نافذة UAC: لا تُعرض هنا',
  'link_down': 'جارٍ إعادة الاتصال',
  'peer_down': 'الطرف الآخر انقطع اتصاله… بانتظار عودته',
  'link_back': 'عاد الاتصال',
  'ended_peer': 'قطع الطرف الآخر الاتصال',
  'ended_replaced': 'تم استبدال الجلسة',
  'ended_timeout': 'انتهت الجلسة لأن الطرف الآخر لم يعد خلال دقيقتين',
  'ended_lost': 'انتهت الجلسة، يرجى الاتصال من جديد',
  'ended_restarted': 'أُعيد تشغيل التطبيق على الجهاز الآخر، فانتهت الجلسة',
  'ended_by_me': 'انتهت الجلسة',
  'err_conn_lost': 'تعذّرت إعادة الاتصال، انتهت الجلسة',
  'file_declined': 'وصل طلب ملف: نقل الملفات غير مدعوم في تطبيق الجوال',

  // errors (same wording as the desktop app)
  'err_offline': 'الجهاز غير متصل أو الرقم غير صحيح',
  'err_bad_password': 'كلمة المرور غير صحيحة',
  'err_updating': 'الجهاز الآخر يثبّت تحديثاً الآن، حاول بعد دقيقة',
  'err_updating_wait': 'الجهاز الآخر يثبّت تحديثاً الآن. سنعيد المحاولة تلقائياً حتى يعود.',
  'err_rejected': 'تم رفض الاتصال',
  'err_busy': 'الجهاز مشغول بجلسة أخرى',
  'err_locked': 'محاولات خاطئة كثيرة، حاول بعد دقيقة',
  'err_timeout': 'انتهت مهلة الاتصال',
  'err_invalid_id': 'أدخل رقماً من 9 خانات',
  'err_no_password': 'أدخل كلمة المرور',
  'err_self': 'لا يمكنك الاتصال بجهازك نفسه',
  'err_rate': 'محاولات كثيرة، انتظر قليلاً',
  'err_not_connected': 'غير متصل بالسيرفر',
  'err_denied': 'رفض صاحب الجهاز الاتصال',
  'err_frame': 'وصل إطار بحجم غير مقبول وتم تجاهله',

  // settings
  'settings': 'الإعدادات',
  'settings_saved': 'تم الحفظ',
  'reset_defaults': 'استعادة الإعدادات الافتراضية',
  'reset_done': 'عادت الإعدادات الافتراضية',
  'reset_confirm': 'تعود كل الإعدادات إلى قيمها الأولى (لا يتغيّر رقم هاتفك ومفتاحه). متأكد؟',
  'yes': 'نعم',
  'no': 'لا',
  's_server': 'السيرفر',
  's_server_addr': 'عنوان السيرفر',
  's_server_hint': 'يبدأ بـ wss:// (اتصال مشفّر). إن كتبت الاسم فقط أضفنا wss:// تلقائياً.',
  's_server_bad': 'عنوان غير صالح. اكتب اسم السيرفر فقط، مثل link.zakiai.io',
  's_server_apply': 'يُطبَّق العنوان الجديد في الاتصال التالي',
  's_picture': 'الصورة',
  's_quality_mode': 'جودة الصورة',
  's_fps': 'عدد الصور في الثانية',
  's_jpeg': 'جودة الضغط',
  's_scale': 'حجم الصورة',
  's_touch': 'اللمس',
  's_direct': 'اللمس المباشر (المؤشر يتبع إصبعك)',
  's_direct_hint': 'مغلق = لوحة لمس: حرّك إصبعك لتحريك المؤشر مثل لوحة اللابتوب.',
  's_sens': 'سرعة المؤشر',
  's_wheel': 'سرعة التمرير',
  's_invert': 'عكس اتجاه التمرير',
  's_long': 'مدة الضغطة الطويلة (النقر الأيمن)',
  's_pointer': 'إظهار المؤشر على الشاشة',
  's_haptics': 'اهتزاز خفيف عند النقر',
  's_device': 'الجهاز',
  's_keep_awake': 'إبقاء شاشة الهاتف مضيئة أثناء الجلسة',
  's_resume': 'العودة إلى الجلسة المفتوحة عند فتح التطبيق',
  's_remember': 'تذكّر كلمة المرور على هذا الهاتف',
  's_remember_hint': 'مغلق افتراضياً. عند التفعيل تُحفظ مشفّرة في مخزن أندرويد الآمن ويمكن مسحها بزر «نسيان».',
  's_forget': 'نسيان الجهاز المحفوظ وكلمة مروره',
  's_forgot': 'تم المسح',
  's_identity': 'هوية هذا الهاتف',
  's_identity_hint': 'رقم الهاتف في السيرفر ومفتاحه محفوظان مشفّرين على الهاتف. مسحهما يعطي رقماً جديداً.',
  's_new_identity': 'رقم جديد للهاتف',
  's_identity_done': 'تم إنشاء رقم جديد',
  's_unit_fps': 'صورة/ث',
  's_unit_ms': 'م.ث',
  's_about': 'حول التطبيق',
  's_version': 'الإصدار',
};

/// Arabic text for [key], with `{name}` placeholders filled from [params]. An unknown key shows itself
/// (a test makes sure that never happens in the code).
String t(String key, [Map<String, Object?>? params]) {
  var s = kAr[key] ?? key;
  if (params != null) {
    params.forEach((k, v) => s = s.replaceAll('{$k}', '$v'));
  }
  return s;
}
