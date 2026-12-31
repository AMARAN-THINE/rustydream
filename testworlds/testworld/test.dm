mob
    icon = 'blank.dmi'
    var/myint = 1
    var/mystr = "one"
    Login()
        src.loc = locate(5,5,1)
        src << "Welcome to the test world"
        spawn(3)
            src.myint = 305419896
            src << "bump"
        spawn(6)
            src.mystr = "changed"
            src << "bump2"

obj
    icon = 'blank.dmi'
    density = 0

turf
    icon = 'blank.dmi'
    density = 1

world
    mob = /mob
