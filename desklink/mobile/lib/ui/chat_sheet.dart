// «المحادثة» of the quick menu: the same chat as the Windows app's side panel, both ways. While the sheet is on screen what arrives is
// read at once (no badge, no notice); when it is closed a message shows a notice at the top and an unread badge on the menu button.
// The history belongs to the session (viewer.dart) and stays while the sheet is closed.
import 'package:material_ui/material_ui.dart';

import '../core/viewer.dart';
import '../l10n/ar.dart';
import 'theme.dart';

Future<void> showChatSheet(BuildContext context, ViewerController c) async {
  c.setChatOpen(true);
  try {
    await showModalBottomSheet<void>(
      context: context,
      backgroundColor: kBarColor,
      isScrollControlled: true,
      showDragHandle: true,
      constraints: BoxConstraints(maxHeight: MediaQuery.sizeOf(context).height * 0.85),
      builder: (_) => ChatSheet(controller: c),
    );
  } finally {
    c.setChatOpen(false);
  }
}

class ChatSheet extends StatefulWidget {
  const ChatSheet({super.key, required this.controller});
  final ViewerController controller;
  @override
  State<ChatSheet> createState() => _ChatSheetState();
}

class _ChatSheetState extends State<ChatSheet> {
  final TextEditingController _text = TextEditingController();
  final ScrollController _scroll = ScrollController();
  int _shown = 0;

  ViewerController get c => widget.controller;

  @override
  void dispose() {
    _text.dispose();
    _scroll.dispose();
    super.dispose();
  }

  void _send() {
    if (c.sendChat(_text.text)) _text.clear();
  }

  @override
  Widget build(BuildContext context) {
    return ListenableBuilder(
      listenable: c,
      builder: (context, _) {
        final log = c.chat;
        if (log.length != _shown) {
          _shown = log.length;
          WidgetsBinding.instance.addPostFrameCallback((_) {
            if (_scroll.hasClients) _scroll.jumpTo(_scroll.position.maxScrollExtent);
          });
        }
        final can = c.chatCanSend;
        return SafeArea(
          child: Padding(
            key: const ValueKey('chat-sheet'),
            padding: EdgeInsets.fromLTRB(16, 0, 16, 12 + MediaQuery.viewInsetsOf(context).bottom),
            child: Column(
              mainAxisSize: MainAxisSize.min,
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                Text(t('chat_title'), style: const TextStyle(fontSize: 17, fontWeight: FontWeight.w700)),
                const SizedBox(height: 8),
                Flexible(
                  child: log.isEmpty
                      ? Padding(
                          padding: const EdgeInsets.symmetric(vertical: 24),
                          child: Center(child: Text(t('chat_empty'), textAlign: TextAlign.center, style: const TextStyle(color: kMutedColor))),
                        )
                      : ListView.builder(
                          controller: _scroll,
                          shrinkWrap: true,
                          itemCount: log.length,
                          itemBuilder: (_, i) => _Bubble(msg: log[i]),
                        ),
                ),
                if (!can)
                  Padding(
                    padding: const EdgeInsets.only(top: 6),
                    child: Text(t('chat_link_down'), style: const TextStyle(fontSize: 12, color: Color(0xFFFFB454))),
                  ),
                const SizedBox(height: 8),
                Row(
                  children: [
                    Expanded(
                      child: TextField(
                        key: const ValueKey('chat-input'),
                        controller: _text,
                        minLines: 1,
                        maxLines: 4,
                        maxLength: ViewerController.kChatTextMax,
                        buildCounter: (_, {required currentLength, required isFocused, maxLength}) => null,
                        textInputAction: TextInputAction.send,
                        onSubmitted: (_) => _send(),
                        decoration: InputDecoration(hintText: t('chat_hint'), isDense: true),
                      ),
                    ),
                    const SizedBox(width: 8),
                    IconButton.filled(
                      key: const ValueKey('chat-send'),
                      tooltip: t('chat_send'),
                      onPressed: can ? _send : null,
                      icon: const Icon(Icons.send),
                    ),
                  ],
                ),
              ],
            ),
          ),
        );
      },
    );
  }
}

class _Bubble extends StatelessWidget {
  const _Bubble({required this.msg});
  final ChatMsg msg;

  @override
  Widget build(BuildContext context) {
    final mine = msg.mine;
    return Align(
      alignment: mine ? AlignmentDirectional.centerStart : AlignmentDirectional.centerEnd,
      child: Container(
        margin: const EdgeInsets.symmetric(vertical: 3),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
        constraints: BoxConstraints(maxWidth: MediaQuery.sizeOf(context).width * 0.78),
        decoration: BoxDecoration(
          color: mine ? const Color(0x331F9D8A) : kPanelColor,
          borderRadius: BorderRadius.circular(12),
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            if (!mine && msg.who.isNotEmpty)
              Text(msg.who, style: const TextStyle(fontSize: 11.5, color: kBrandLight)),
            Text(msg.text),
          ],
        ),
      ),
    );
  }
}
