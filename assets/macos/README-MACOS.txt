Как установить и открыть Диктор (Dictor) на macOS
=================================================

Шаг 1. Перетащите Dictor.app в Программы
----------------------------------------
Перетащите значок Dictor.app на ярлык Applications (Программы) в этом окне.
Не запускайте приложение напрямую из образа .dmg.


Шаг 2. Если macOS блокирует первый запуск (Gatekeeper)
------------------------------------------------------
Проект бесплатный с открытым исходным кодом и собирается без платного
сертификата Apple Developer ID и нотаризации Apple. При скачивании через
браузер (Safari, Vivaldi, Chrome) macOS ставит на файл метку карантина
и при первом открытии может показать предупреждение: «Не удалось открыть…»
или «Apple не может проверить программу на наличие вредоносного ПО».

Важно: начиная с macOS 15 Sequoia, старый способ «ПКМ -> Открыть» больше
не работает для неподписанных приложений — используйте любой из двух способов ниже:

Способ А — мышкой (через Системные настройки):
  1. Попробуйте открыть Dictor.app из папки «Программы» и нажмите «Готово» / «ОК»
     на окне предупреждения.
  2. Откройте: Системные настройки -> Конфиденциальность и безопасность.
  3. Пролистайте вниз до раздела «Безопасность» — рядом с уведомлением о Dictor.app
     появится кнопка «Всё равно открыть». Нажмите её и подтвердите паролем / Touch ID.

Способ Б — одной командой в Терминале (быстрее всего):
  1. Откройте приложение «Терминал» (нажмите Cmd + Пробел и введите Terminal).
  2. Скопируйте и выполните команду (она снимает карантинную метку браузера):

     xattr -dr com.apple.quarantine /Applications/Dictor.app

  3. После этого открывайте Dictor.app как обычно из «Программ».


Шаг 3. Выдайте права для диктовки
----------------------------------
Разрешите доступ только к микрофону. Запустите и остановите диктовку
из меню Dictor, затем вставьте текст с помощью Command-V.


------------------------------------------------------------------------

How to install and open Dictor on macOS (English)
=================================================

1. Drag Dictor.app into Applications (do not run directly from the .dmg).
2. Because this open-source release is ad-hoc signed without paid Apple
   Developer notarization, macOS Gatekeeper blocks browser-downloaded apps on
   first launch (macOS 15 Sequoia+ removed Right-Click -> Open):
   - GUI option: double-click Dictor.app in Applications -> click Done/OK ->
     open System Settings -> Privacy & Security -> scroll down -> click
     "Open Anyway".
   - Terminal option (fastest): run
       xattr -dr com.apple.quarantine /Applications/Dictor.app
3. Allow Microphone access. Start and stop dictation from the menu bar,
   then paste with Command-V. Accessibility access is unnecessary.
